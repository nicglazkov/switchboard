# Chat, voice and desktop controls

## Start a quick chat

Choose **Quick chat** on the board. If the box is empty, Switchboard can reuse the last computer, folder, account, model and effort saved here. Check the destination before you start. **More options** opens the full form. **Auto** can pick an available computer for any supported agent.

## Read a conversation

On Mac, Windows and Linux, open a supported terminal chat. Choose **Chat** to read messages and tool activity, answer questions or write a reply. Choose **Terminal** for the program's own display and keyboard commands. Switching views leaves the same chat running. This computer remembers your choice for that chat. Chats without a terminal open directly as conversations.

Choose the icon on a chat card to change it. The server shares the choice with other devices. **Settings > Appearance > Chat icons** hides the icons on this computer only.

## Talk to Switchboard

Choose **Voice** on the board. Use **Talk** or press F6. You can change the shortcut to F7 or F8 in the panel. Try “Which chats need me?” or ask to start a chat. If two names match, add the computer name.

Listen to the proposed action before saying yes. Say “cancel” to drop it. The microphone pauses during playback. **Pause** stops listening. **Close voice** ends the conversation with Switchboard. Submitted work continues. Check the chat before repeating a request after a connection loss.

The desktop uses local speech software. The words go to the home computer. A message you confirm can reach the chat's provider. Switchboard does not send microphone audio to the server or require a separate voice API key.

| System | What you need |
|---|---|
| Mac | Microphone and speech permissions, with on-device recognition available |
| Windows | An installed English recognizer and a Windows speech voice |
| Linux | PocketSphinx for listening and eSpeak NG or eSpeak for playback |

If a speech engine is missing, type in the chat. On iPhone use the voice button in a chat for spoken turns with that chat.

## Menu bar and alerts

Turn on **Keep alerts on when I close the window** in **Settings > Notifications**. Closing the window now minimizes the app. Quit ends background alerts. The Mac menu bar or system tray can show how many chats need you. Click the count to open the only chat that needs you. If several need you, choose one in For you. Only the count goes to the status item. Linux needs an AppIndicator library and desktop support.

## Seasons and reading

In **Settings > Appearance**, choose a fixed season or **Automatic**. Automatic uses the date and your choice of hemisphere. It never needs your location. The colors change in light and dark mode. The 3D harbor can show snow, blossoms or autumn light. Turn seasons off to restore the usual colors.

Use **Text size** for the interface and **Terminal > Text size** for terminal letters. Turn on reduced motion in the operating system to limit animation. Screen readers can use the names and roles on controls such as the scheduled work button, account switch and text size choices. A label on a button does not describe every part of the harbor. Use the board for chat details.

## Local terminal input

On Windows, Ctrl+C goes through the same ConPTY input pipe as a paste. When a program stops reading, the interrupt waits behind the blocked write. ConPTY does not expose a separate foreground process group interrupt or an input flush like a Unix terminal. Close the local terminal tab to end the shell and cancel pending input. Closing a tab can lose unsaved work.

## File names in Changes

Switchboard lists files whose names cannot be read as UTF-8, but leaves their lines unavailable. Different names can look identical after decoding. Rename the file locally to a valid UTF-8 name to inspect its changes in the app.
