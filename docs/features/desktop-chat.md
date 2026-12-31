# Chat, voice and desktop controls

## Small windows and larger text

When the board buttons need a second line, they start on the left. In New chat, the folder list gives the first message more room. Scroll the form above the timing choices to see the remaining options.

In Settings, the sidebar scrolls to the selected page. Open Computers to bring the first computer names into view. In Appearance, each season shows its light and dark colors together.

## Start a quick chat

Choose **Quick chat** on the board. If the box is empty, Switchboard can reuse the last computer, folder, account, model and effort saved here. Check the destination before you start. **More options** opens the full form. **Auto** can pick an available computer for any supported agent.

Choose **Attach files** or **Paste file**. With **Auto**, pick the computer that should receive the files. Check its project folder. You can keep typing during the upload. If the start gets no answer, check the board first. Pressing Enter won’t repeat an uncertain start.

## Read a conversation

On Mac, Windows and Linux, open a supported terminal chat. Choose **Chat** to read messages and tool activity, answer questions or write a reply. Choose **Terminal** for the program's own display and keyboard commands. Switching views leaves the same chat running. This computer remembers your choice for that chat. Chats without a terminal open directly as conversations.

Choose the icon on a chat card to change it. The server shares the choice with other devices. **Settings > Appearance > Chat icons** hides the icons on this computer only.

## Send while Claude Code is working

Send a message as usual. If the background chat has an empty text box and no other terminal attached, Switchboard sends the message to Claude Code without stopping the reply. Claude Code decides when to read it.

If the helper can’t use the text box, the message stays in the usual queue. An idle chat isn’t restarted while somebody types there, or while a draft or a question is open. If something else is in the way for a minute, Switchboard closes a list that was left open, or restarts the chat with the message. If delivery is unconfirmed, check the chat before sending again. Switchboard won’t type the message a second time. If your home computer doesn’t answer for 15 seconds, the app says so and keeps trying.

## Send when awake and idle

Type a message without attachments. If the chat is busy, asleep or waiting for an answer, choose **Send when awake and idle**. On iPhone, tap the clock beside the message box. The option needs a connection to your home computer and support from both the server and the chat’s helper.

The message won’t wake the chat or answer a question. Answer separately or wake the chat yourself when you’re ready. If the computer stays offline, the chat stays asleep or a question stays open, the wait ends after 15 minutes. Work already running in a sub-chat or background command can take up to four hours. If delivery is unclear, check the conversation before sending again.

## Talk to Switchboard

Choose **Talk** in the title bar or press **F6**. On the board you talk to Switchboard, even if you’ve selected a row. Try “Which chats need me?” or “What’s running?” Say “Open Work” to talk to a chat named Work. To talk directly to a chat, open it and choose **Talk** or press **F6**. You can choose F7 or F8 in the panel.

Listen to Switchboard’s question, then say “Sure” or “Not now,” or choose **Yes** or **No**. Answer agent questions and approve actions in the chat. See [What you can ask by voice](voice-routes.md).

**Mute** stops listening. **Close voice** ends the conversation. Work you already sent continues. Check the chat before repeating a request after a connection loss.

The desktop uses local speech software. The words go to the home computer. A message you confirm can reach the chat's provider. Switchboard does not send microphone audio to the server or require a separate voice API key.

| System | What you need |
|---|---|
| Mac | Microphone and speech permissions, with on-device recognition available |
| Windows | An installed English recognizer and a Windows speech voice |
| Linux | PocketSphinx for listening and eSpeak NG or eSpeak for playback |

If the microphone stops, check microphone access and the default input, then choose **Resume**. If a speech engine is missing, type in the chat. On iPhone, tap **Talk** in Chats to talk to Switchboard. To [talk to one chat](voice-routes.md), open it and tap the voice button.

## Menu bar and alerts

Turn on **Keep alerts on when I close the window** in **Settings > Notifications**. Closing the main window now minimizes the app. Alerts can still arrive while it’s minimized. Quit ends background alerts. The Mac menu bar or system tray can show how many chats need you. Click the count to open a waiting chat. Click again to go to the next one. If the chat runs in another terminal, the board shows its details. Only the count goes to the status item. Linux needs an AppIndicator library and desktop support.

If a chat link leaves out the computer, Switchboard checks for one matching chat. When the list is incomplete or more than one chat matches, the board opens instead.

## Seasons and reading

In **Settings > Appearance**, choose a fixed season or **Automatic**. Automatic uses the date and your choice of hemisphere. It never needs your location. The colors change in light and dark mode. The 3D harbor can show snow, blossoms or autumn light. Turn seasons off to restore the usual colors.

Use **Text size** for the interface and **Terminal > Text size** for terminal letters. Turn on reduced motion in the operating system to limit animation. Screen readers can announce changes during setup and while checking waiting work. They can use the names and roles on controls such as the scheduled work button, account switch and text size choices. A label on a button does not describe every part of the harbor. Use the board for chat details.

In a separate terminal window, use **Ctrl+F6** to move between areas. Put the cursor in the terminal before pasting. When a button has focus, paste stays out of the terminal.

## Local terminal input

If a local program stops reading a paste, press Ctrl+C to cancel the rest and ask the program to stop. Text it already read may still take effect. Closing the tab cancels pending input and ends the shell. On Windows, this also closes programs Switchboard could track with the shell. Save your work before closing the tab.

## File names in Changes

Switchboard lists files whose names cannot be read as UTF-8, but leaves their lines unavailable. Different names can look identical after decoding. Rename the file locally to a valid UTF-8 name to inspect its changes in the app.
