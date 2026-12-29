---
description: The notifications Switchboard sends, on the desktop and on the iPhone, when each one fires, and how to turn each one off.
---

# Notifications

<p class="sb-meta">Last validated: Nov 22, 2026</p>

!!! note ""
    Phone notifications exist only for the iPhone app, which you can't download today. There are none for
    Android.

Notifications tell you that a chat needs you when you aren't looking at the board, the app's main view of every
chat. This page lists each notification, when it fires, and how to turn it off.

## Clear an alert everywhere

On desktop, open **Notices** and choose **Dismiss on all devices** for the alert. On iPhone, swipe to dismiss the chat notification. Once your home computer receives the dismissal, other devices can clear the same alert. A device that’s offline may still show it until it reconnects.

Dismissing an alert leaves the question open. Open the chat to answer it. A new question in the same chat gets its own alert.

## How it works

A message from Switchboard can show in three places.

| Where | Who sends it | Needs |
|---|---|---|
| A system notification on your computer | The desktop app | The app to be open |
| A notice inside the app | The desktop app | Nothing |
| A notification on your iPhone | The home computer, through Apple's push service | The iPhone app, and a push key on the home computer |

The home computer is the one of your computers that runs Switchboard itself. Desktop notifications never leave
your computers. An iPhone notification carries a chat's name, a computer's name and a short status line through
Apple's push service. See [Privacy and security](../privacy.md).

### On your computer

The desktop app posts four system notifications.

| Notification | When it fires |
|---|---|
| A chat needs you | A chat starts waiting for you: Claude asked a question or wants a permission, or a message you typed is held. It shows the chat's name, what it's waiting for and its computer |
| **A task Claude sent is waiting** | A task that one of your chats sent to another computer is waiting at a prompt that only you can answer |
| A chat finished | A chat finished working after five minutes or more, and **Finished chats** is on for iPhones. It goes away when you look at the chat on any device |
| A task finished | Something you started from the app, such as **Start fresh**, a new chat or **Resume**, finished or failed while you weren't watching it |

None of them shows while a Switchboard window is in front, because the board already shows the same thing. You
get one notification each time a chat starts waiting, however often it updates, and Switchboard removes it when
the chat stops waiting. The chat notifies again once it has gone back to work and then waits for you again.

You don't get a notification when the app starts or when a chat goes cold. A chat that has waited for more than
a day is parked and stays silent.

Click a notification to open the board at that chat. When the chat asks for a permission, its card is there.

### Inside the app

Short messages appear in the bottom right corner of the window. Open **Notices** to see them again. Choose **Dismiss** for one local notice or **Clear all** for the list, then confirm. To clear a chat alert everywhere, use **Dismiss on all devices**.

### On your iPhone

The home computer sends five kinds, to every iPhone that is signed in to it, even when the app there is closed.

| Kind | When it fires |
|---|---|
| **Questions** | A chat asked you something or needs a permission, and it still waits 10 seconds later. It names the chat, the computer and what it wants. You get one for each question. A task that another chat sent only notifies when it's stopped at a prompt that only you can answer |
| **Finished chats** | A chat finished working after five minutes or more. Shorter replies, chats you stopped, and chats that other chats sent don't notify |
| **Held messages** | Switchboard held a message you typed into a large chat that has gone cold. The notification goes out 20 seconds after the hold, unless you answer first. You get one for each held message, and not again for the same chat within 30 minutes of your answer |
| **Finished tasks** | Something you started from an app finished or failed while no app was showing it. Tasks that a chat sent, and ones you cancelled, don't notify |
| **Hard limit** | Your budget's hard limit was reached and stopped chats. Once a day, and not on a day you lifted the limit |

A notification that can't be delivered within a day is dropped.

When you answer a question or dismiss its alert on one device, the home computer clears it everywhere. An
iPhone needs an app version that knows this. If you closed the app by swiping it away, its old notifications go when
you next open it.

## Use notifications

### Allow notifications on your computer

Desktop notifications are on when you install the app. If you set up the home computer from the app, it asks about
them, and they start off. Your system may ask once whether Switchboard may show
notifications. If you said no, you can allow it in your system's notification settings.

### Set up iPhone notifications

The home computer needs a push key from an Apple developer account before it can send anything. Until it has
one, **Settings**, **Notifications** says **iPhone notifications aren't set up**. See
[The apps](../apps.md#iphone-notifications).

On a new home computer the iPhone kinds are off. Setup asks about them, and you can turn each one on in **Settings**,
**Notifications**.

## Turn off notifications

Open **Settings** and select **Notifications**.

| Switch | Group | Default | Applies to |
|---|---|---|---|
| **When a chat needs you** | **On this Mac** (**On this computer** on Windows and Linux) | On | This computer only. It covers all four desktop notifications |
| **Questions** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Finished chats** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Held messages** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Finished tasks** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Hard limit** | **On your iPhone** | Off on a new home computer | Every iPhone |

Two more settings apply to every iPhone. They're in **Settings**, **Notifications** in the desktop app and
in the iPhone app.

- **Quiet hours** stop phone notifications between two times of day, in the home computer's time zone. A question
  that is still waiting when they end is sent then. Nothing else is sent later, but you'll see it in the app.
- **Hide text** leaves chat names and words out of phone notifications, so the lock screen only says that a chat
  needs you. The home computer can't tell if a phone is locked, so the text is left out when it's unlocked too.
  It also covers Live Activities that start after you turn it on.
- **Notify me about sub-chats too** is off by default, also on existing installs after an update. While it is off,
  sub-chats trigger no phone alert, desktop notification or badge when they ask, finish or get a message; they report to
  their parent, and questions only you can answer still show quietly on the parent's row. By default, notifications fire
  only when a chat you started cannot go on without you (**Questions** and **Held messages**); **Finished chats**,
  **Finished tasks** and **Hard limit** start off for both new installs and existing installs where you never turned them on.
- **Messages between chats** (`chat_notify`) is off by default, also after an update. While it is off, messages one chat
  sends to another (dispatches, `tell_chat`, `tell_parent`, automatic reports to a parent, and chat/server `continue` or
  `handover` messages) never trigger a push notification, desktop notification, Live Activity or alert entry. A message
  you typed yourself that failed to arrive still alerts as before. Turning it on in **Settings**, **Notifications**
  requires a second step (**Confirm, I want to enable** / **Cancel**); nothing is saved until you confirm.

### API for apps (`chat_notify`, two-step confirmation)

Apps (desktop and iPhone) read `chat_notify` (boolean; missing means `false`) from `GET /api/prefs`, `GET /api/sessions`
(`prefs.chat_notify`), and `GET /api/alerts` (`settings.chat_notify`). Only a person's app request (`SwitchboardApp`,
`SwitchboardDesktop`, or `SwitchboardAndroid` `User-Agent` with `X-Switchboard: 1`) can change it; any non-app caller
(tools, chats, scripts, helpers) gets `403`.

- **Turn on (requires explicit confirmation in the same request):**
  - Request: `POST /api/prefs`
    ```json
    {"chat_notify": true, "chat_notify_confirm": true}
    ```
  - Success (`200`): full prefs JSON including `"chat_notify": true`.
  - Without `"chat_notify_confirm": true` (`400`):
    ```json
    {"ok": false, "error": "Turning on \"Messages between chats\" requires explicit confirmation (chat_notify_confirm: true)."}
    ```
  - From a non-app caller (`403`):
    ```json
    {"ok": false, "error": "Only a person can change this, in the Switchboard app."}
    ```
- **Turn off (no confirmation required):**
  - Request: `POST /api/prefs`
    ```json
    {"chat_notify": false}
    ```
  - Success (`200`): full prefs JSON including `"chat_notify": false`.
- **UI flow for iPhone:** show a switch labeled **Messages between chats** with subtitle *"Off unless you turn it on.
  Sends an alert each time one chat writes to another."* Tapping to turn it on reveals a second step with
  **Confirm, I want to enable** and **Cancel**; do not send `POST /api/prefs` until the user taps **Confirm, I want to
  enable**. Turning it off sends `{"chat_notify": false}` directly.

You can also turn the desktop switch off from the command palette. Press ++cmd+k++ (++ctrl+k++ on Windows and
Linux) and select **Turn off needs-you notifications**.

Notices inside the app can't be turned off.

## Limitations

- Desktop notifications come only while the desktop app is open, because the app posts them itself.
- One switch covers all desktop notifications. You can't turn off one kind and keep the others.
- While **Questions** is on for iPhones, the home computer decides what is news for the desktop app too. Then a question comes after
  10 seconds, goes away when you answer it on any device, and waits until quiet hours are over.

## Troubleshooting

### No notification when a chat needs you

1. Check that **When a chat needs you** is on in **Settings**, **Notifications**.
2. Check that your system allows notifications from Switchboard, and that a focus or do-not-disturb mode isn't
   holding them.
3. Check that no Switchboard window is in front. The app doesn't notify you about a board you're looking at.

### The same chat doesn't notify twice

You get one notification each time a chat starts waiting. See [On your computer](#on-your-computer).
