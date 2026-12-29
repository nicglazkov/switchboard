# Second opinion and Show me

Open a chat with a Git project. On the desktop choose **Review & pictures** or **Review** in a narrow window.
On iPhone open the chat menu and choose **Second opinion and Show me**.
The home computer and the computer running the chat must be online and up to date.

## Ask for a second opinion

Second opinion uses Claude Code with all tools turned off, so it is only offered on Codex chats. Codex cannot turn off its read tools yet.

1. Wait for Codex to finish. Write a short description of what changed. Include the relevant file names and line numbers. Leave out private material.
2. Choose **Preview review**. Switchboard checks Claude Code on the same computer. Check the account, project, revision and exact message. A plus after the commit identifies tracked edits. New untracked files are outside this check.
3. Choose **Cancel** to edit the summary. Choose **Start review** to send the displayed message to Claude Code using the displayed account's plan.
4. Choose **Check again** for the answer. Reopen this page in the original chat to find the review later. A clean result means the reviewer reported no problem in the summary. A failed or uncertain review does not mean the change is safe.

Open a saved review to read the conversation. You can return to the original chat or ask the reviewer another question. Preview shows the earlier exchange and your new question together. Check the words before sending. Each reply stays with its question on the computer running the chat, so you can reopen it on either device after a restart.

Follow-ups need an updated helper, the same account and the same project revision. If the code changed, start a new review. The reviewer sees only the text in the preview and has no project tools.

Several chats can share a checkout. Switchboard does not send the checkout, a diff or a private transcript.
Your typed summary goes through your home computer to the helper for preview. The helper removes lines that look like credentials or hidden paths. It cannot recognize every secret. Check every word before sending.
Each question starts a separate run without project tools. Findings stay in the review. A file link opens nearby lines from a matching committed revision when available. Nothing is applied to the project or typed into the original chat.

## Compare two pictures

1. Before asking for a change, export the project preview as **preview.png** at the root of the Git project. You can also use a PNG the agent already made. Pick the viewport and theme in the preview. If a command is needed, review and run it yourself.
2. Enter the file name and describe the view, size and theme. Choose **Preview Before**. Check for private information. Choose **Discard** or **Save picture**. Saving Before replaces both previous pictures.
3. Ask for the change. Once it is ready, export the same view at the same size and theme. Choose **Preview After** and save it. If the file was made earlier, the recorded revision and time describe when it was imported.
4. Compare the pictures side by side on desktop or switch between **Before** and **After** on iPhone. On iPhone, **Show both pictures** lets you compare them together. Choose **Zoom** for details. Different dimensions are flagged. A missing picture does not change the chat result.

Use a still PNG up to 720 KB, 4,096 pixels per side and 9 megapixels. Use letters, digits, spaces, underscores or hyphens in the name.
No screen recording, window capture, build or launch runs here. The preview travels privately through the home computer to your app.
Saved copies stay on the chat's computer. A discarded preview is removed there. An abandoned preview is cleaned up on a later check after 15 minutes.
**Delete saved pictures** removes Switchboard's copies. The exported project files stay where they were.
Switchboard does not send these pictures to an agent. Files in the project may be readable by agents working there.

## Show a short clip

Export an MP4, MOV or WebM up to 20 MB in the Git project root. Use a simple name such as `preview.mov`. Keep the original extension and avoid extra dots in the name. A test can leave the file there too. Under **Short clip**, enter its name and choose **Preview clip**. Switchboard never starts a recording. The copy includes the original sound and metadata. Review them before saving.

On iPhone, tap Play on the paused video. On desktop, **View clip** opens a local player in your browser. Playback starts muted. Use the player’s full-screen control to expand it. If the format won’t play, choose **Open file** in Switchboard. The external player may play sound.

**Save clip** keeps one private copy with this chat on its computer. **Replace clip** changes only that copy. **Discard preview** leaves any saved clip alone. **Remove clip** leaves the project file and pictures alone. No clip is sent to a provider.

## Check a finished change on desktop

In **Review & pictures**, choose **Run checks** to compare the chat’s claims with the tracked files on its computer. The time is UTC. Run again after edits. Results stay in the window.

To opt in on that computer, put a JSON object in `folder-checks.json` in the helper’s Switchboard data folder. Use the exact absolute Git project root as each key, for example

```json
{"/work/shop": ["whitespace", "tracked-clean", "staged-clean"]}
```

**whitespace** runs `git diff --check HEAD`. **tracked-clean** checks for tracked changes since HEAD. **staged-clean** checks only staged changes. A failure means Git found a problem or difference. Disabled or inconclusive checks say **not checked**. No custom commands, builds or project tests run. Untracked files are outside these checks. Projects with submodules are skipped. The reply excerpt stays in the app.
