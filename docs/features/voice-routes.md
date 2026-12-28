# Talk to a chat

Select a chat on the board or open its tab. A floating chat takes priority over the board. In a separate chat window, use the shortcut. Choose **Voice** or press **F6**. The panel shows the chat title, microphone state and the latest words. You can read the chat while you talk. Choose F7 or F8 in the panel if you use F6 in Terminal.

The first time you start, allow microphone and speech access. Wait for **Listening**. In hands-free mode you can talk through several turns. A soft sound marks the start. You hear another sound when the message is accepted and a cue when it is your turn again.

- **Take your time** keeps your words together through long pauses. You can also say “Let me talk” or “Wait until I ask you to respond.” Say “I’m done” or “Okay, go ahead” to send, or choose **Finish and send**.
- **Mute** stops the microphone. You can still hear the answer. If you had started talking, check your words before sending. **Clear words** removes the current draft.
- **Press each turn** leaves the microphone off between turns. On Mac, hold the shortcut while talking and release it to finish. You can also click **Talk**.
- On Mac, speak during an answer to interrupt it. You can also click **Interrupt** or press the shortcut. Say “Hold on” to interrupt speech only. “Stop”, “Stop working” and “Cancel that” ask the agent to stop its work. If the helper cannot check for open questions, stop work in the chat.
- Answer questions and approve actions by clicking in the chat. Voice pauses the microphone for these. A sleeping chat needs **Wake and send**.
- **Close voice** ends the conversation. Changing chats or leaving the window also stops voice. Work already sent continues.

If a connection fails, open Voice again in the same chat. Check whether the message arrived before choosing **Retry**. Retry is available for 14 minutes from the start of delivery and keeps the same message ID. If the retry expired, check the chat before sending new words. **Discard saved turn** removes the local copy. It cannot recall a message.

## Sound and privacy

Speech recognition and playback use installed software. Switchboard asks for microphone access only after you start. It never saves or uploads microphone audio. The short sounds bundled with the app are the same as on iPhone.

The Mac uses Apple's on-device English speech recognition and an English system voice. Headphones help prevent echo. Check the output before starting again after a device change. Windows uses System.Speech with an installed English recognizer. Linux uses PocketSphinx and eSpeak, with aplay for cues. On Windows and Linux the microphone turns off during playback. Use the shortcut to interrupt. If a required part is missing, type in the chat.

Recognized words travel as chat text. Very long messages can become a text file on the chat's computer. The desktop saves recognized words and delivery details in its local cache. After a crash, check the last words. Speech that the recognizer had yet to return cannot be recovered. The helper can tell the agent that the conversation is spoken and include the part of the reply you heard. Older helpers may give longer answers. Code, tables and paths generally stay on screen. Check the chat for exact details.

## How desktop turns reach home

The desktop opens a separate conversation for one home, computer and chat. It posts `on` to `/api/voice_mode` and renews every 45 seconds. Closing requests `off`. Without renewal the lease lasts 90 seconds.

Each turn has a new message ID before preparation. The `next` request carries the conversation ID, message ID, words, interruption and continuation details. The desktop saves the returned `send` text unchanged. It sends that text to `/api/message` with the message ID and `voice: true`. Preparation and delivery have separate HTTP request IDs. An uncertain retry repeats its original request. An explicit wake after a refusal gets a new HTTP request ID for the changed body.

The first transcript read establishes a starting point. The panel reads new prose from subsequent updates. After sending, it waits for the matching user entry so an interrupted reply cannot become the next answer. It never uses spoken text as an approval or types it into a terminal. A chat that only accepts terminal input needs the keyboard.

The older `/api/voice` ticket route is separate. This panel does not send commands there.

## On iPhone

Wait for **Listening** or the start sound. The phone needs microphone and speech permission and downloads Apple’s speech model for your language the first time. For a long explanation, choose **Take your time** before you start and tap **Send** when you finish. In **Hold to talk**, press and keep holding while you speak.

The first sound after you finish means the phone heard your turn. Check the chat if delivery is uncertain. During long work you may hear a short update or a soft sound. You can speak again. Say “Hold on” to quiet the reply. In a working chat, say “Stop”, “Stop working” or “Cancel that” on its own to request cancellation. Tap to grant permission.

Both voices use the phone for recognition. Microphone audio stays on the phone. Recognized text goes to your chat. If you choose ChatGPT voice, OpenAI receives text to read aloud through your plan. If that reader disconnects, the phone takes over. You may hear the current sentence again. Ending voice leaves work already sent running.
