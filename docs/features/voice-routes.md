# Voice turns

Use the usual authenticated JSON POST to `/api/voice`. Never upload audio. Keep the words and the reply out of logs.

* `session` is a fresh random identifier per conversation, 16 to 80 ASCII letters, digits, underscores or hyphens.
* `text` is one final recognition result, up to 4000 printable characters. Start without a `ticket`. Use the same app and connection address throughout.
* Play the returned `say` in full with the microphone off. Only after playback succeeds, send the next utterance with the returned `ticket` and `heard: true`. Never reuse an earlier ticket. If playback fails or the user interrupts, discard it.
* `confirm: true` requires a separate spoken yes. A safe question first takes “allow once”, “deny” or an option number. A reply after “What should I say back?” proposes another message. Every change gets its own confirmation. Say “cancel” to drop a turn. Changes expire after 45 seconds.
* With `watch: true`, keep the microphone off and poll with the ticket and empty text every three seconds for up to 15 minutes. An empty `say` means keep waiting. A new ticket replaces the previous one. Closing stops polling, leaving submitted work running.
* An ordinary response has `ok: true` even when nothing was found or sent. Without a ticket, the next phrase starts fresh and invalidates earlier tickets in that session. With `listen: true`, listen for it after playback. On connection loss, check the chat before trying again.

Try “Which chats need me?”, “Read the question in Launch”, “Tell Launch on desk to run tests”, or “Go check on the CI for Atlas”. Repeat an ambiguous request with “on” and the computer name. If two names still match, choose on screen.

## Desktop controls

Choose Voice on the board or press F6 in the active window. Pick F7 or F8 in
the panel to change the key. Switchboard reserves the selected key while the
app has focus. Use another key if you need that one in Terminal.

Hands-free listens after playback when a reply is needed. Press each turn
keeps the microphone off until you press Talk or the shortcut. In either mode
you must hear the full question before you can confirm. Pause cancels the
pending question. Switching windows closes voice. A job already sent keeps
running. Check the chat if a reply was interrupted.

Use headphones. Speech uses the Mac's on-device English recognizer and voice,
Windows System.Speech with an installed English recognizer, or PocketSphinx
and eSpeak on Linux. After changing the default microphone, pause and press
Talk again. If recognition or playback is unavailable, type in the chat.
