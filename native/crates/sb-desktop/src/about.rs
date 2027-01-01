//! About Switchboard (Switchboard > About Switchboard): a small window of its own, as macOS apps do. The icon, name
//! and version, the build and what it runs on, the server it talks to, Copy version info, and What's new with an
//! entry for every version. For bug reports: Copy diagnostics (version, build, OS and the last 200 log lines) and
//! Show log (the log folder, src/logs.rs). Open source licenses opens the notices for everything the app is built
//! from (native/packaging/THIRD-PARTY-NOTICES.txt, made by native/scripts/notices.sh).

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};

use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// One group of a version's notes. A version lists only the groups it needs, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Added(&'static [&'static str]),
    Changed(&'static [&'static str]),
    Fixed(&'static [&'static str]),
    Removed(&'static [&'static str]),
}
use Group::{Added, Changed, Fixed, Removed};

impl Group {
    /// The group's label and its notes.
    pub fn parts(&self) -> (&'static str, &'static [&'static str]) {
        match *self {
            Added(n) => ("Added", n),
            Changed(n) => ("Changed", n),
            Fixed(n) => ("Fixed", n),
            Removed(n) => ("Removed", n),
        }
    }
}

/// A version and its notes, by group.
pub type Release = (&'static str, &'static [Group]);

/// What each version changed, newest first. Add an entry with every version bump. One note is one change, in a
/// sentence or two. A note about one system alone starts with its label ("Windows:", "macOS:", "Linux:", "iPhone:",
/// "Android:", "Server:"). scripts/changelog.py writes CHANGELOG.md from this list.
pub const RELEASES: &[Release] = &[
    (
        "0.9.61",
        &[Fixed(&[
            "A message is no longer held back because Claude Code suggests a next message in its empty text box. Switchboard took the suggestion for your draft.",
        ])],
    ),
    (
        "0.9.60",
        &[
            Changed(&[
                "A message to a Codex chat goes into the running chat within seconds, also while Codex works. Before, it waited until the whole reply was over.",
                "Messages between chats arrive while the other chat works. Before, they waited for its background work, and after four hours they failed.",
                "If the home computer doesn’t answer, the desktop app says so after 15 seconds. Before, the message only said “Sending”.",
                "A chat that wrote a message that couldn’t be delivered is told why, and gets its text back.",
            ]),
            Fixed(&[
                "A message no longer restarts a waiting Claude chat because of a draft in its terminal. The draft stays.",
                "A menu that was left open in a chat’s terminal no longer holds a message back for more than about a minute and a half.",
                "A message to a long chat that had been quiet for a while is sent. Before, it could end with “Not sure it arrived”.",
                "Windows: Codex gets a message about four seconds sooner, and new Codex chats no longer stop at “Hooks need review” because of Switchboard.",
                "Windows: The open terminal of a chat comes back by itself after you send a message.",
            ]),
        ],
    ),
    (
        "0.9.59",
        &[
            Changed(&[
                "iPhone: The app says sooner that a message arrived, or why it has to wait.",
                "iPhone: The first chat you open after starting the app shows its messages sooner.",
            ]),
            Fixed(&[
                "A message that waited for a menu in the chat’s terminal goes in within seconds after the menu closes. Before, it could take a minute.",
                "A message that is only a photo, or that ends in a photo’s file name, is sent. Before, it could stay in Claude Code’s text box.",
                "After you send a message from the Chat page of an open terminal, the note “Not sure it arrived” goes away once Claude has it, and the next message can be sent.",
                "iPhone: The top bar and open pages take on the new colors when the iPhone changes between light and dark.",
            ]),
        ],
    ),
    (
        "0.9.58",
        &[
            Added(&[
                "New: If the home server on this computer isn’t running, the app has a button that starts it.",
                "New: Claude Code and Codex can be installed and signed in to from New chat.",
                "New: The home computer’s helper updates from the app, without a command.",
                "New: On a Mac, Settings > Server can bring the home server up to the app’s version.",
                "New: On a Mac, removing Switchboard asks whether to remove the app and the home server, or just the app.",
            ]),
            Changed(&[
                "iPhone: Scanning the code is enough to connect on your own network. You no longer type an address.",
                "A new home server starts when you log in to the computer. You can turn that off in Settings.",
                "The first time you open the app, it shows a welcome instead of a network error.",
                "The installer opens the app when it’s done.",
                "The question about your Claude folder waits until setup is finished.",
            ]),
            Fixed(&[
                "A message to a Claude chat that is awake goes into the running chat. Before, each one restarted Claude, and the Claude app announced a new session every time.",
                "A message reaches a Claude chat while background agents run in it. Before, it waited until all of them were done.",
                "A draft in the chat’s terminal no longer holds up a message. Claude puts the draft away and brings it back afterwards.",
                "When a message does have to wait, for example for a permission prompt, the app says what for.",
                "iPhone: A chat keeps its place, title and buttons while a message wakes it, and your message shows once.",
                "iPhone: The newest text stays above the keyboard, in the chat and in the terminal.",
                "iPhone: A photo you sent shows as a picture instead of a file path.",
                "A chat stops saying Working once Claude has answered.",
                "iPhone: After a message wakes a Claude chat, the phone shows the new reply instead of staying on the old copy.",
                "iPhone: The app no longer closes by itself right after it connects to a home computer.",
                "A message you write while the home computer is away stays where you typed it.",
                "Windows: A new terminal finds Claude Code and Codex right after they were installed.",
                "Windows: Removing the home server in PowerShell asks first and keeps the app.",
                "A computer keeps its theme and terminal settings when it becomes the home computer.",
                "Windows: Opening Switchboard while it runs brings its window to the front.",
            ]),
        ],
    ),
    (
        "0.9.57",
        &[
            Added(&[
                "New: A Windows PC can be the home computer, set up straight from the app. The download is larger, because the server comes with it.",
                "New: A second Mac joins from the app itself, without a command.",
            ]),
            Changed(&[
                "Switchboard uses much less processor time on your computers while chats are open.",
                "When Claude Code isn’t set up yet on a computer, the app says exactly what to do there and keeps the text you typed.",
                "iPhone: Every tap shows right away that it was heard, also while the home computer is slow or away.",
                "iPhone: Settings pages stay readable and scrollable while a change is being saved.",
                "iPhone: A link opened without a connection waits up to a minute and says so.",
            ]),
            Fixed(&[
                "Messages to one chat no longer wait on each other in a circle.",
                "A chat you stopped stays stopped.",
                "A chat no longer stays on Working after an API error that has no stop reason.",
                "iPhone: Messages and photos you send while the home computer restarts now arrive.",
                "iPhone: The caption stays visible while a photo uploads.",
                "Windows: Ctrl+C works in a terminal on this computer again. Sometimes it did nothing.",
                "A message sent to a chat that has since restarted now reaches it instead of failing.",
                "iPhone: Large text no longer cuts off chat titles, folder paths, schedules or the buttons under a chat.",
                "iPhone: A name you typed is still there if saving it fails.",
                "iPhone: Tapping a widget opens the page it shows.",
                "The account menu in New chat follows its button when the window changes size.",
                "An answered question no longer also shows as a message being sent.",
            ]),
        ],
    ),
    (
        "0.9.56",
        &[
            Added(&[
                "Android: A chat stopped by a plan limit can continue by itself after the reset.",
                "Android: You can start a sub-chat from a chat, read what each model is good at, and choose which notifications you get.",
                "Android: Auto shows which computer a new chat goes to and why.",
                "Android: Prepare a project on a computer, hand it over when a computer goes to sleep, and run a big job with several agents.",
                "Android: Choose how Codex asks before it acts, switch a chat to another agent, and pick from the same color sets as on iPhone.",
                "Android: Retry a picture that didn’t upload.",
                "Android: Attach several files at once to a new chat, send it with Enter on a keyboard, and open one with Control, Shift and J.",
            ]),
            Changed(&[
                "With one computer, the apps no longer repeat its name everywhere.",
                "The home computer does less work each time it refreshes the list of chats.",
                "Quiet chats in History and a computer’s settings load faster.",
                "iPhone: Setup shows a small picture for each step.",
                "Android: The microphone and spoken answers recover better when the phone’s speech service stops halfway.",
                "Voice shows exactly what the chat received and answered, code included.",
                "A message that takes longer than usual says what it’s waiting for, on every screen.",
                "Setup and the installers say what is missing and what to do next. Adding a computer no longer asks for Claude Code first.",
            ]),
            Fixed(&[
                "If a computer disconnects before your message goes out, Switchboard retries when it reconnects. If the message may have arrived, check the chat before sending it again.",
                "A message set to wait for a quiet chat no longer holds back the ones you send after it.",
                "Quick chat remembers the last model you used with Google’s agent.",
                "A picture pasted while a chat is starting again reaches the chat.",
                "A closed or stopped terminal says so when a paste couldn’t go in.",
                "Releasing a push guard says for each copy whether it’s confirmed.",
                "Files whose names differ only in how an accent is stored no longer overwrite each other when work moves to a Mac.",
                "Windows: Codex installed with npm can start chats.",
                "Uninstalling leaves files alone that only look like Switchboard’s own.",
                "Switching to another home computer no longer leaves lists or notices from the first one on screen.",
                "Files work with Auto in More options.",
                "Voice: A long story you’re dictating stays open when the connection drops.",
                "iPhone: A chat keeps its place after a voice call and while a message is being sent.",
                "Settings you turned off stay off after an update from a very old version.",
                "Windows: Setup no longer needs OpenSSH when computers are linked with a code.",
                "A chat that couldn’t start says why, such as a full disk, a missing folder or an expired sign-in.",
                "iPhone: Table cells with several lines, long lists, wide changes and tall pictures show in full, and long chat titles wrap.",
                "iPhone: A chat no longer jumps to the end while you scroll.",
                "Windows: If installing the home computer fails, your choice to start it at sign-in is put back.",
                "A failed update shows up again after you chose Later, and a restart only counts as done once the server really restarted.",
                "An answer to a question no longer looks undelivered after it went through.",
                "iPhone and Android: If a permission opens while your message is being typed into a terminal, the message is held back and never answers it.",
                "A picture pasted on the desktop goes straight into your message while the chat is still starting.",
                "Android: Turning off a kind of notification also removes the ones already showing.",
                "Moving a chat to another computer skips computers that can’t run its agent.",
            ]),
        ],
    ),
    (
        "0.9.55",
        &[
            Added(&[
                "Android: At a plan limit you can move a chat to another account from the chat itself. You see what comes along first.",
                "Android: The chat list can group chats by project and shows when an update is waiting.",
            ]),
            Changed(&[
                "A message that has to wait says what it’s waiting for.",
                "Stopping many chats at once takes seconds instead of minutes.",
                "Usage shows when a plan limit resets in more places.",
            ]),
            Fixed(&[
                "A message to a busy chat no longer waits until all work is done because it couldn’t go in at the first try.",
                "A message to a chat that only has a command running in the background goes in at once. The command keeps running.",
                "Pasted code keeps the indentation of its first line.",
                "If a message couldn’t be delivered, its words come back so you can send them again.",
                "iPhone and Android: Wide tables, nested lists, long file paths, long notes and diffs show in full.",
                "iPhone: The note about a chat that didn’t start opens the message it’s about.",
                "Android: Messages still go out when the phone’s storage is full or damaged.",
                "Android: Tapping an old alert no longer replaces the chat you opened after it.",
            ]),
        ],
    ),
    (
        "0.9.54",
        &[
            Changed(&[
                "Several messages can leave at once from the desktop app, also while a file is still uploading or the chat is busy.",
                "Android: A message whose reply got lost goes again by itself. It arrives once.",
                "iPhone and Android: Answers that contain code blocks inside code blocks are no longer read aloud in full.",
                "Pull request pages have a button that opens a chat to fix them.",
            ]),
            Fixed(&[
                "A message to a busy Claude chat no longer waits because the chat is also open in a terminal, or because it starts with a photo.",
                "When it isn’t clear whether a message arrived, the app looks it up on the home computer before it asks you.",
                "Talking over a spoken answer that contains “not” no longer turns your sentence around.",
                "iPhone: Words from the voice board no longer show up in the chat you opened from it.",
                "Android: The sign-in rows name the computer they belong to.",
            ]),
        ],
    ),
    (
        "0.9.53",
        &[
            Changed(&[
                "A message to a busy Claude chat reaches it during its turn. It no longer waits for the turn to end.",
                "iPhone: A second message leaves right after the first, even while the first is still on its way.",
                "iPhone: In a voice call you can ask the next question before the first one is answered.",
                "Voice calls on the desktop follow the same rules as on iPhone. Your sentences stay whole and an answer is spoken as soon as it’s there.",
                "Android: Messages go out at once in every chat, also while a question is open or a long job runs.",
                "Android: Files has places and recent folders, History can search inside messages, and New chat lets you pick the Claude account.",
                "Android: Settings has sub-chat notifications and permissions, and you can pick a chat’s tools from the library.",
                "Android: Switching models can stop the current reply, and shows what the switch may cost.",
            ]),
            Fixed(&[
                "Pasted code keeps its indentation and line breaks when it starts a new chat.",
                "Two pull requests with the same number in different repositories no longer mix.",
                "The terminal menu opens at once when a folder on the computer’s path can’t be reached.",
                "iPhone: Two quick taps on the list open only the first chat.",
                "iPhone: After a break in the connection, open pages load again by themselves.",
                "iPhone: A short noise no longer swallows your spoken answer.",
                "Uninstalling also removes the link that opens the app at sign-in.",
            ]),
        ],
    ),
    (
        "0.9.52",
        &[
            Changed(&[
                "For you is now a private list of reminders. A chat can add one, but it never waits for you to tick it, asks about it or hears what you did with it.",
                "iPhone: Messages go out the moment you send them. If the chat is asleep or busy, your home computer wakes it or gives it the message when it can take one.",
                "iPhone: The app has a new look, with the same layout and colors on every page.",
                "iPhone: In a voice call, your words stay together as one message when you stop to breathe. The page shows the same words the chat gets.",
                "iPhone: Talk over a reply in a voice call and it stops. Say “mm-hm” and it carries on.",
                "iPhone: Usage shows how much is left before anything else, and models from the chat’s own agent come first when you switch.",
            ]),
            Fixed(&[
                "The update chip says when the list of versions couldn’t be read.",
                "If the new app can’t start after installing, the installer says so and shows where it is.",
                "A Codex chat no longer looks failed after it has replied again.",
                "If the app quits before a schedule is confirmed, the form comes back with your details when you open Schedules again.",
                "The app tells you on the next start when an update couldn’t install on quit.",
                "Windows: New Codex chats keep the line breaks in your message.",
                "iPhone: After an account switch, the new chat opens without the extra wait.",
            ]),
        ],
    ),
    (
        "0.9.51",
        &[
            Added(&[
                "On desktop, use Tab and Shift-Tab to move through New chat, the folder picker and Settings. Screen readers name more buttons as you go.",
                "On desktop and iPhone, see how long a subagent worked and how many tokens its last reply used, when available.",
                "Android: Start and follow Antigravity, OpenCode and GitHub Copilot chats without opening a terminal.",
                "Android: See which chats started other chats and open a child chat from its parent.",
                "Android: Talk with an agent in a spoken call. Your voice stays on the phone, and answers that need a decision wait for your tap.",
            ]),
            Changed(&[
                "New chat shows the choices available for the agent on the computer you pick.",
                "Chat status labels now use the same colors on desktop, iPhone and Android, in light and dark mode.",
                "iPhone: Follow each step as you pair your phone and choose what to turn on.",
                "iPhone: The app prepares the board, long chats and picture previews in the background.",
            ]),
            Fixed(&[
                "Auto can tell a Claude account from a Codex account with the same name on another computer.",
                "New chat picks the account from the folder settings of the computer you chose.",
                "A computer or phone you renamed keeps its name when you pair it again.",
                "iPhone: Fixed ways the app could close while you pick a model or search in a terminal.",
                "iPhone: Show earlier messages works after Find takes you far back in a long chat.",
                "Android: Switching home computers keeps drafts and messages waiting to send with the right chats.",
                "Android: When a reply fails, the chat says Failed and its details explain why.",
                "Removing Switchboard leaves personal budget files alone when their contents differ from the app’s settings.",
            ]),
        ],
    ),
    (
        "0.9.50",
        &[
            Added(&[
                "During a desktop voice call, pick a chat at the top and use Mute or End. When you start a chat by voice from the board, the call follows it.",
                "Show a short clip next to a chat’s changes. Enter the name of an MP4, MOV or WebM in the project’s top folder, preview it, then save a private copy with the chat.",
                "iPhone: Select several chats and act on them together. You see the result for each one.",
                "Windows: Choose the model for Antigravity chats and set the effort when the model offers it.",
            ]),
            Changed(&[
                "On desktop, look under Waiting and scheduled work for slow starts, uploads and model changes. If an answer goes missing, you can retry some requests there.",
                "iPhone: Chats need less work to open, scroll and follow a long reply.",
                "iPhone: When your home computer can’t be reached, one notice replaces the stack above your chats.",
                "On Mac and Linux, removing the app shows which files go to the Trash and which stay.",
            ]),
            Fixed(&[
                "Change computers in New chat on desktop and you can send the selected files to the new computer. The app says if you need to choose any again.",
                "On desktop, New chat names the first file that failed to upload and explains why.",
                "Changing the model works from the same place in working, idle and sleeping chats, and shows the reason if it can’t.",
            ]),
        ],
    ),
    (
        "0.9.49",
        &[
            Added(&[
                "Search messages from all five agents. Older helpers can search only Claude Code and Codex chats.",
                "On desktop and iPhone, choose Send when awake and idle. Your message waits up to 15 minutes without waking the chat or answering a question.",
                "In a voice call, say “Check on” followed by a chat’s name to open it. During the three-second countdown before a new chat starts, say “Wait” to pause or “No” to cancel.",
                "Ask the board “Anyone need me?” or “Which computers are up?” Say “The second one” to pick from a list, or “Say that slower” to hear a question again.",
                "iPhone: Choose a chat at the top of a voice call. You can switch chats without ending the call.",
                "In Notices, choose Dismiss on all devices to clear an alert everywhere. You can also dismiss it from an iPhone notification. The question stays open.",
                "iPhone: Browse Actions in Search or open Actions in a chat to find a setting or command.",
                "iPhone: Switch chats, move tabs or close a group from Open tabs. Clear saved terminal screens for closed tabs in Settings.",
                "iPhone: Read What’s new in About Switchboard even when you’re offline.",
                "Android: Open Projects from Computers to group folders, split them apart or undo a join. Grouping leaves your files alone.",
                "Android: Usage shows more accounts, their plan limits and reset times when available.",
                "If setup installed a new home server, you can undo the other changes first, then stop the server and back up its files. Earlier installations stay in place.",
                "On Mac and Linux, you can review and remove helpers before deleting the app. The list shows which programs and settings you’ll lose.",
            ]),
            Changed(&[
                "Usage shows when each reading was taken. When Switchboard can confirm that several computers use the same account, it shows the newest reading in one place.",
                "Voice replies start sooner. When the board offers to start a chat, say “Yes, and use Codex” to choose an agent. You can also ask a question without losing your request.",
                "By default, up to 100 sub-chats can work at once. To change the limits, open Chats in Settings.",
            ]),
            Fixed(&[
                "iPhone: Opening a chat or scrolling back through messages no longer makes the app quit. An open chat keeps updating after your phone was locked.",
                "Short replies appear sooner on desktop and iPhone. On iPhone, the page follows a growing reply when you’re at the bottom.",
                "iPhone: Pictures, pastes and long messages no longer say Sending after the chat receives them.",
                "Several chats can start at once on the same computer.",
                "Switching agents opens the right chat view or terminal for the new agent.",
                "In long chats, selecting a search result now takes you to the matching message even when the words span two lines.",
                "Windows: Closing a local terminal tab also closes programs Switchboard could track with the shell, even if a paste got stuck.",
            ]),
        ],
    ),
    (
        "0.9.47",
        &[
            Added(&[
                "For a job with just a goal, ask the master for a plan before starting workers. Edit the steps and approve the plan when you’re ready.",
                "Combine work on several GitHub issues into one draft pull request. After the final review passes, push the reviewed branch yourself, then open the draft from the job.",
                "Change approvals for a managed Codex chat from the desktop inspector or iPhone chat details. Switchboard waits for the reply to finish and restarts Codex with the same history.",
                "iPhone: In Quick chat with Auto, pick photos or files first. Then choose which computer gets them. Your message and folder stay in place.",
                "iPhone: Open Page timings in Settings to see how long pages took to show content. Saved results count. Live updates can arrive later.",
            ]),
            Changed(&[
                "Switchboard reconnects automatically when you change networks. If a computer is slow to answer, you can keep looking at the last chat list.",
                "Spoken answers can start sooner. On Windows and Linux, you can talk over a reply with headphones or when the system reports that echo cancellation is on.",
                "iPhone: When you return to a chat, folder or job, you can see the saved page while it refreshes.",
                "When the board asks whether to stop a named chat, you can say “Sure” or “Go ahead”. If you add instructions, Switchboard asks again.",
                "The desktop app skips more updates when its windows are hidden. Computers can reuse earlier checks of unchanged chat files while the board is open.",
            ]),
            Fixed(&[
                "Voice understands “Please stop” as a request to stop work. Say “Give me a second” to pause without stopping the task.",
                "If the first reply reports a sign-in failure after a switch, Open original chat now works for Antigravity, OpenCode and Copilot too.",
                "Codex chats now warn you if they started without the Chrome bridge you requested.",
                "Narrow desktop windows leave more room for chat names in History and your first message in New chat. Settings brings computer names into view above the bottom buttons.",
            ]),
        ],
    ),
    (
        "0.9.46",
        &[
            Added(&[
                "Quick chat remembers your last choices. Attach files and keep typing while they upload. With Auto, choose which computer gets the files.",
                "Ask the board “Where did we fix the login bug?” It checks chat titles and available first and last messages. If it offers two chats, try “No, the other one”.",
                "Optional Board helper uses your Claude plan. It can send your question, the last exchange, chat titles, states and up to three short replies to Claude Haiku. It starts off.",
                "Preview shared instructions, skill files and selected preferences for one computer. Apply the changes together with backups. Check which programs to install and which keys to add separately.",
                "Turn on Save after replies for one chat. If its computer sleeps, you can continue from the last save on another computer. Only mark work Safe to repeat if it can run again.",
                "iPhone: Search can open Jobs, Waiting tasks, Activity, Schedules, Connections and Provider setup.",
                "iPhone: Compare two report pictures side by side, repair tool paths and see the chats on one computer.",
            ]),
            Changed(&[
                "The board groups chats by project by default. You can switch back to computers. Joining or splitting projects changes the list and leaves files in place.",
                "One Talk button in the desktop title bar follows the board or the open chat. Waiting tasks explain what they need and when retrying could start a second chat.",
                "Desktop setup shows what each undo step keeps. Choose which new devices to disconnect. Removing the desktop app leaves the home server and chats in place.",
                "Screen readers can announce setup and waiting task updates. More desktop controls follow your text size.",
                "iPhone: Larger buttons are easier to tap. The working indicator turns in place.",
            ]),
            Fixed(&[
                "After a move, Switchboard pauses pushes from both copies until you choose one. You can change that choice later. Direct Git pushes can still go through before the original reconnects.",
                "An open question stays in Needs you even after a long quiet spell.",
                "Narrow desktop windows leave room for the toolbar, Activity button and usage panel.",
                "Desktop alerts can reach you while the window is minimized. Quit still stops them.",
                "iPhone: Sending three photos just after typing no longer cancels the send. A message and its sending bubble now change together when delivery is confirmed.",
                "iPhone: Search no longer counts a live chat twice while loading older matches.",
            ]),
        ],
    ),
    (
        "0.9.45",
        &[
            Added(&[
                "Talk to the board in everyday words. Ask “What’s waiting?” or “Which computers are online?” while discussing a request, then pick up where you left off.",
                "Say “Start a new chat” and give the computer, agent and task in separate turns. You can change your mind before you confirm.",
                "Say “Read the last reply from Work” to hear an answer. To stop a busy chat from the board, say “Stop Work” and confirm with “Yes”.",
                "Set a time or token limit for one job. When it reaches the limit, new work waits and running chats can finish. Leave either limit blank to skip it.",
                "Review project notes even if you use just one computer. Compare versions and put a saved note in an empty chat draft without sending it.",
                "iPhone: Voice can resume after a call when the phone allows it. Voice settings show the battery change after half an hour of uninterrupted conversation on battery power.",
                "iPhone: Attach files in Quick chat with Auto selected. Choose the computer for the files without leaving the form.",
                "iPhone: Search for “current folder” to open the chat’s files. With a keyboard, use Command+Shift+F for Files and Command+Shift+[ or Command+Shift+] to move between tabs.",
                "iPhone: Show both pictures of a change together. You can also copy a review, check results, commands and output.",
            ]),
            Changed(&[
                "Workers stay with their job on the board. If the master stops or reaches a limit, open the job to see unanswered worker questions.",
                "Before scheduling a chat after a plan reset, check the task, computer, account and earliest start. If the server reports a different reset time, check it again.",
                "When you review matching permission requests together, Switchboard checks your selection again before answering. Changed questions need a fresh review.",
                "Desktop menus and confirmation buttons are easier to use with larger text, a keyboard or a screen reader.",
                "iPhone: Chat headings take up less space while you type, leaving more room for messages above the keyboard.",
            ]),
            Fixed(&[
                "Pasting while a desktop button has keyboard focus no longer sends text to the terminal. Closing a board menu gives the keyboard back to the board.",
                "A question alert can still appear if its chat arrives late. A link without a computer name opens the board when Switchboard can’t tell which chat you meant.",
                "A chat planned for after a plan reset starts within 15 minutes of the time shown, even if the provider reports nothing new. Its computer still has to be on.",
                "Windows: After an update, Switchboard checks that the old program file is the one it replaced before removing it.",
            ]),
        ],
    ),
    (
        "0.9.44",
        &[
            Added(&[
                "When Switchboard asks whether to start a chat or send a message, say “Sure, go ahead” or “Not now.” You can also choose Yes or No on screen.",
                "Talk from the board to ask “What’s running?” or say “Start a chat about testing the new layout.” Switchboard asks before starting the chat.",
                "If the server port changes, enter the new address and choose Replace. Switchboard offers this when one saved address matches the host and connection type.",
                "Click the number on the Switchboard icon to open a chat that needs you. Click again for the next chat.",
                "Ask Claude Code a follow-up question about its review of a Codex change. Open a linked finding to see the lines it refers to.",
                "When two agents have different notes about a project, compare them and choose which version to keep. The original files stay as they were.",
                "If a job stops during a merge, you can look at both copies of a conflicting file before deciding what to do.",
                "In desktop setup, choose Unpair selected devices to disconnect just the devices you pick. You can review the list before confirming.",
                "Windows: Review what Switchboard will remove before you uninstall it.",
                "iPhone: Open Jobs from Chats to give a team of agents a job. Check the estimate before you start.",
                "iPhone: Use a keyboard shortcut to start voice. Tap Send now to send what you’ve said so far, or Clear words to start over.",
            ]),
            Changed(&[
                "Android: Sub-chats appear under their parent. You can see which ones are starred and how many are parked.",
                "iPhone: Use a keyboard to move through chat search results and open the selected chat.",
                "Android: Check which computer will stay home before you confirm the change.",
                "iPhone: In Open tabs, you can move a tab or star a chat directly below its title.",
                "iPhone: Buttons are larger, and fewer controls appear twice on the same screen.",
                "Android: When you answer a request to start or message a sub-chat, you can see which other requests your answer covers.",
                "If the desktop app detects a change in audio output during a conversation, it pauses voice. Check your headphones and choose Resume.",
                "If a schedule skips a start because it can't tell whether the last chat finished, it tells you where to check.",
                "If you interrupt a spoken reply, the chat can tell how much you heard. Update the helper on the chat’s computer to use this.",
            ]),
            Fixed(&[
                "A computer you remove stays off the list even if an older connection report still includes it.",
                "Android: If sign-in fails after switching agents, you can open the previous chat.",
                "iPhone: When New chat is set to Auto, tapping the attachment button takes you to the computer picker, even after a long message.",
                "iPhone: Usage, Settings and New chat refresh when home reconnects. An older reply no longer undoes a provider change.",
                "iPhone: Opening a draft before its account loads no longer clears the model you chose for an account that pays by credit.",
                "The desktop app tries to reconnect when the microphone stops responding. If voice pauses after sleep, check your microphone and choose Resume.",
                "Changing ports updates local download links and addresses on the home computer. If interrupted, the server tries to finish the change at startup.",
                "If an update stops halfway, the installer keeps the previous server until it can finish restoring it.",
            ]),
        ],
    ),
    (
        "0.9.43",
        &[
            Added(&[
                "Ask Claude Code to review a summary of a Codex change. Compare pictures you saved before and after.",
                "Choose which copy of a project Auto uses. A computer can keep its own version of a shared file.",
                "Settings has a notice for updates on each home computer, and setup can undo a step where it stopped.",
                "iPhone: nearly every setting the desktop has, such as keep awake, answers for each agent, server logs, saved setups and the order of computers.",
                "iPhone: voice keeps listening through long pauses, stops when you talk over it, and picks up again after a call or a lost connection.",
            ]),
            Changed(&[
                "iPhone: taps answer right away. A change no longer waits for every computer, and pages you've opened before show at once.",
                "iPhone: the agent's icon is on every chat, wherever it's listed.",
                "Activity keeps one line per chat that another chat started, so your own entries stay in the list.",
                "The helper on each computer wakes up less often.",
            ]),
            Fixed(&[
                "Drafts, waiting messages and answers stay with their home computer and project after you switch.",
                "If Switchboard can’t confirm a message, schedule or job was saved, it asks you to check.",
                "When delivery is unclear, check the chat before sending again.",
                "The installer runs one at a time and leaves nothing beside the app.",
            ]),
        ],
    ),
    (
        "0.9.42",
        &[
            Added(&[
                "When several chats ask to run the same command in the same folder, For you can show them together. You pick which ones to answer.",
                "Usage says when a plan runs out at the current pace. New chat can wait for the reset instead.",
                "Watch a pull request from a chat's Changes. Failed checks, reviews and comments show up there, and Start fix sends the chat to work on them.",
                "Search the list of computers in New chat.",
                "iPhone: try sample chats before you connect a home computer.",
                "iPhone: move groups up and down, change a chat's model and effort in one step, and settle which of two home computers counts.",
                "Rename linked computers in Devices, on the desktop and the iPhone.",
            ]),
            Changed(&[
                "The board stays in place when you click a card or the status line changes.",
                "Setup keeps your choices when you go back, check again or continue later, and can undo what it added.",
                "Activity on the desktop shows the same history as the iPhone, up to 200 entries.",
                "The computer widgets on the iPhone also count chats that wait for you.",
            ]),
            Fixed(&[
                "A slow or dropped connection no longer runs an action late, after you were told it failed.",
                "A tool update that fails halfway puts the earlier copy back.",
                "Files dropped into a chat are pasted even when its terminal is slow to answer.",
                "A message to a Codex chat that waits at a question is no longer sent past the question.",
                "iPhone: a chat that couldn't sign in after a switch links back to the original.",
                "Windows: signing in a user with an accented name no longer breaks starting at login.",
            ]),
        ],
    ),
    (
        "0.9.41",
        &[
            Added(&[
                "Talk with a chat out loud on the desktop. It answers in short spoken sentences.",
                "iPhone: Talk on the Chats page asks which chat you mean, or starts a new one, before you pick anything.",
                "iPhone: a ChatGPT plan can be the voice of any chat, also one that runs Claude. It's off until you turn it on, and it uses that plan.",
                "iPhone: Quick chat on the Chats page starts a chat with your usual choices.",
                "A chat whose last turn ended in an error says Failed and gives the reason.",
                "Choose how your devices connect, Tailscale or your own relay, in Settings and during setup.",
                "Setup has a Start at login switch for the home server.",
            ]),
            Changed(&[
                "An install without questions no longer turns on start at login by itself. Pass --service to ask for it.",
                "A phone you rename keeps its new name on every computer.",
                "Shared files keep your own part of a file, also after a blank line.",
            ]),
            Fixed(&[
                "Pictures an agent can't read are refused before they're sent, so they no longer break the chat.",
                "Work that was waiting for a computer starts as soon as that computer is back.",
                "Group changes show on the board right away.",
                "iPhone: the Computers page no longer freezes.",
            ]),
        ],
    ),
    (
        "0.9.40",
        &[
            Added(&[
                "iPhone: talk with a chat out loud. It listens, answers in short spoken sentences, and stops when you interrupt it. Your words appear as you say them.",
                "iPhone: Take your time keeps listening through pauses, so you can talk for 20 minutes and send it all as one message.",
                "iPhone: History filters, project notes and shared files are on the phone, and Settings shows each computer's context limit.",
                "Copy a message or a code block in the Chat view with one button.",
                "Hold a button to dictate on the desktop, and let go when you're done.",
                "Subagents show as a tree under their chat, in the app and on the iPhone.",
                "Switchboard tells you when the server or a helper on another computer has an update.",
            ]),
            Changed(&[
                "A new home computer turns device keys on by itself, so only devices you paired can reach it. Existing setups stay as they are.",
                "Each agent shows only the controls that work with it. The docs list what every agent can do.",
                "Moving work to another computer shows which ignored files would come along before you agree.",
                "History includes Antigravity, OpenCode and Copilot chats from start to end.",
                "The board, chat details and pop-ups fit narrow windows.",
            ]),
            Fixed(&[
                "Approved setup commands no longer run twice after a restart.",
                "A project copy stays while a command still works in it.",
                "Setup no longer follows a linked folder out of the project.",
                "A chat you wake with its whole history no longer starts from a summary.",
                "Large boards refresh with less work for the server.",
                "A budget you typed is kept when saving it fails.",
                "You can schedule a chat for a computer that's off right now.",
            ]),
        ],
    ),
    (
        "0.9.39",
        &[
            Added(&[
                "Send one message with another model or effort. The chat goes back to its usual choice after the reply.",
                "Prepare can copy a project to another computer and run its setup commands with one approval.",
                "Open a waiting task to see which chat sent it and what it needs to start.",
                "Separate several project copies at once and see why Switchboard grouped them.",
                "The board can list your work by project. Rows show each computer's kind, offline sub-chats and questions from any computer.",
                "Sent by chats lists every task your chats sent, with who sent it and a Stop button. Change start moves waiting work to another time.",
                "New chat says why a computer can't be picked and links to the setting or setup that fixes it.",
                "iPhone: pick many photos and files at once. Each one shows its progress, and you can cancel it or try again.",
                "iPhone: set how many sub-chats may work at once in Settings, Sub-chats. No limit is one of the choices.",
            ]),
            Changed(&[
                "Codex chats show their messages, tool activity and changed files in the Chat view, and History can filter them.",
                "Sleeping chats are marked in the list of chats that need you.",
                "Every chat shows the icon of its agent. The separate icon for each chat is gone.",
                "The usage panel has a new layout. An account you use on several computers has one row when Switchboard can confirm it's the same one.",
                "Cards on the board are as tall as what they say. Files, Accounts, New chat and Settings fit a narrow window.",
                "iPhone: Graphite and Harbor are at the top of Settings, with the other colors below them.",
                "iPhone: clearer wording, larger touch areas and one style across all pages.",
                "iPhone: starting the app, opening a chat and changing pages take less time.",
                "iPhone: more pages follow your text size.",
                "iPhone: tables, code and long rows no longer cut off without a hint, and buttons on schedules and activity take less space.",
            ]),
            Fixed(&[
                "A busy computer that answers late now says it's slow to answer. It used to show as offline.",
                "An update on Windows no longer stops with \"Access is denied\".",
                "Restarting the server while a message was on its way could deliver it twice.",
                "Stopping a first install removes what it added and leaves other programs and files alone.",
                "One chat that couldn't be read no longer hides the other chats on that computer.",
                "Search finds matches behind hidden chats and keeps working when the disk is full.",
                "A changed clock or a restart no longer makes Switchboard lose track of a running Codex chat.",
                "Pairing a different computer under an old name no longer keeps the old computer's permissions.",
                "macOS: the app in the zip download is signed and checked by Apple, like the other download.",
                "iPhone: a new chat starts without a file attached, and a typed answer goes only to the question you see.",
                "iPhone: messages send from the chat page again, voice no longer pauses itself, and an open terminal keeps its size.",
            ]),
        ],
    ),
    (
        "0.9.38",
        &[
            Added(&[
                "Schedule a chat to start once or repeat. Choose what to do if it misses a start. Pause it or change the instructions in Scheduled work.",
                "Activity shows what finished, failed or needs you while you were away. Mark an entry read on one device and the others follow. The list sends no alerts.",
                "Hit a plan limit? Review other accounts and agents on that computer. Nothing switches until you confirm.",
                "Group chats by project across computers. Prepare shows the commands a project needs and waits for your approval before running them.",
                "Save checkpoints between replies. If a computer sleeps, carry on from a saved copy elsewhere. When it wakes, choose which copy can push changes.",
                "Choose Chat in a terminal tab to read messages, see tool activity and answer questions. Switch back to Terminal whenever you need it.",
                "Choose Voice on the board to ask what needs you or start a chat. Your computer turns speech into words. Switchboard asks before acting.",
                "A chat can run a build or test on another computer and bring the results back. Remote commands are off by default.",
                "Share instructions, rules and saved agents between computers. Review the changes before applying them, or undo the last copy.",
                "Quick chat can reuse your last computer, folder and account. Open More options to change them before starting.",
                "Check on a big job, see what each worker is doing and review the checks before merging.",
                "Codex chats started through Switchboard can use its tools to check usage, start sub-chats and send work to other computers.",
                "Windows: run Codex in a terminal you can reopen after closing the app. Signing out of Windows ends the running chat.",
                "Windows: manage a home computer from Server settings, including updates and whether the server starts at sign-in.",
                "Linux: install the desktop app and its menu entry from a Debian package on Intel and AMD computers.",
                "Ask a computer to stay awake while plugged in when chats are working or it runs the server. This uses more energy and is off by default.",
                "Pick an icon for each chat. Keep alerts on after closing the window to see how many chats need you in the menu bar or system tray.",
                "Choose a season for the app and harbor, or follow the date. Automatic uses your choice of hemisphere without asking for your location.",
                "iPhone: schedule chats, catch up in Activity and review a switch to another account when you reach a limit.",
                "iPhone: group chats by project, review setup commands and carry on from a sleeping computer’s saved copy.",
                "iPhone: talk to a chat, follow a big job, manage paired devices and choose from sixteen more color themes.",
            ]),
            Changed(&[
                "Auto can choose a computer for any supported agent.",
                "Choose how paired devices connect in Settings, Connections. Use Tailscale, the same network or a configured relay.",
                "Pause setup and come back later. Stop or undo shows which changes you can reverse.",
                "Make interface text up to 50% larger. More controls tell screen readers what they do, and the app follows system preferences for reduced motion.",
                "Linux: new chats can run separately from the helper so restarting it leaves them running. This needs systemd user scopes.",
            ]),
        ],
    ),
    (
        "0.9.37",
        &[Fixed(&[
            "Updating a Mac to 0.9.36 could stop halfway, because its helper didn't run on the Python that Apple includes. This version has everything from 0.9.36 and runs there.",
        ])],
    ),
    (
        "0.9.36",
        &[
            Added(&[
                "A chat can start chats with any provider without asking you. How many work at once is yours to set in Settings, Chats, or pick No limit. Tested with made-up chats only.",
                "A chat that another chat started sends its result or question back by itself. Each provider has its own switch, Never ask me before using this provider. Tested with made-up chats only.",
                "Moving a chat to another computer or agent asks what to bring: a summary or the whole chat. You see how full the new chat gets. Not yet tried between two real computers.",
                "The usage button at the top right lists every account you signed in to, Antigravity included, with its limits and when they reset. Not yet tried in a running app.",
                "Add account offers every agent. Install & sign in replaces Several computers: pick an agent and your computers, and it installs and signs in on each. Tested with stand-ins only.",
                "New chat lists every computer for Codex and uses the Codex already signed in there. A computer that can't start one says why. Tested with stand-ins only.",
                "History can search every message in all your Claude and Codex chats, on every computer. Reading a match never starts the chat. Not yet tried with several real computers.",
                "Open a pull request from a chat's code changes. You see the repository, branch and account first, and only your press sends it. No real pull request was opened yet.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. Moving whole chats and the freer sub-chats need this version on both.",
                "Only questions and messages that couldn't go out send iPhone notifications now, unless you had picked them yourself. Chats messaging each other stay silent, and turning that on asks twice.",
                "The installer, setup, the desktop app and Settings have new, plainer wording.",
                "A chat and the chats it started stay together on the board as one tree, also when the computer of the first one is off. Tested with made-up chats only.",
            ]),
            Fixed(&[
                "A Codex chat that another chat started no longer counts as done while it's still working. Not yet tried with a real long Codex chat.",
                "After a network change, the link between your computers comes back by itself when it had stopped. Not yet tried with a real Wi-Fi or VPN change.",
                "When Codex can't be installed on Windows, the last line says why. Tested with stand-ins only.",
                "iPhone: in app 1.20, chats that another chat started show under it, and opening a chat no longer freezes the app. Not yet tried on a phone.",
            ]),
        ],
    ),
    (
        "0.9.35",
        &[
            Added(&[
                "Answer a Claude chat's permission, question or plan on a card in the desktop app. First turn on \"Answer Claude's questions\" for its computer in Settings. The card was tested with made-up chats only.",
                "Once \"Answer Claude's questions\" is on, anyone who can open your Switchboard can answer too. That computer needs Claude Code 2.1.358 or newer. Not yet tried on a Mac or Windows.",
                "When a Claude chat stops at a plan limit, select Continue at the reset in its details. It goes on once the limit resets. Your budget still counts. Never tried at a real limit.",
                "To have every Claude chat you started go on by itself, turn on Continue every chat at the reset in Settings, Budget. Tested with made-up chats only.",
                "Open the list of what starts later from the top of the board. Tasks for a computer that's off are there too. You can cancel, reorder or retry them. Tested with made-up tasks only.",
                "An open chat in a project shows its branch, how much code changed, and its pull request with checks and review. Tested with made-up chats only.",
                "Select the number of changed files on an open chat to read its code changes, file by file. A file that may hold a key shows no text. Tested with made-up chats only.",
                "The desktop app can tell you when a chat finishes after five minutes or more. It does while Finished chats is on for iPhones in Settings. No real notification was posted yet.",
                "Set quiet hours in the desktop app, under Settings, Notifications. iPhones get no notifications then, and while Questions is on for iPhones, questions wait on your computers too. Not yet tried in a running app.",
                "Hide text is in the desktop app's Settings too. It keeps chat and computer names out of iPhone notifications. Notifications on your computers still show them. Not yet tried in a running app.",
                "iPhone: in app 1.17, answer a chat's permission, question or plan on a card that shows exactly what's asked, for computers where answering is on. Not yet tried on a phone.",
                "iPhone: in app 1.17, set quiet hours in Settings, or turn on Hide text to keep chat and computer names out of notifications. Not yet tried on a phone.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. Answering Claude's questions and continuing at the reset need this version on both.",
                "While Questions is on for iPhones, a question reaches the desktop app after 10 seconds, leaves once you've answered on any device, and waits until quiet hours end. No real notification was posted yet.",
            ]),
            Fixed(&[
                "iPhone: in app 1.17, an alert goes away once you've answered the chat or dismissed the alert on another device. Not yet tried on a phone.",
                "Windows: an older link program that an update left running is stopped about two minutes after this update, unless something still runs through it or it holds the computer's key. Tried with stand-ins only.",
                "Antigravity, OpenCode and Copilot chats no longer forget something about themselves when it comes up while the chat is being saved. Tested with made-up chats only.",
            ]),
        ],
    ),
    (
        "0.9.34",
        &[
            Added(&[
                "When another program has one of Switchboard's ports, the installer and the app's setup name it if they can, and can use another port. Not yet tried with services on a Mac or Windows.",
                "Chats can list, message and stop the tasks they sent to your other computers. Not yet tried with real chats.",
                "After you restore the home computer from a backup, Switchboard asks you to check which devices are paired. Run switchboard-node home checked there when you have. Tried in containers only.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. The new tools for sent tasks need this version on both.",
                "Each chat can have 5 tasks and chats of its own working. Another task waits, also when 5 work on its computer or 12 in all, and starts by itself. Not tried with real chats.",
                "A chat that gets a task is asked to report the result, the files changed, the checks run and what's left. Chats already running keep the old wording. Not yet tried with real chats.",
            ]),
            Fixed(&[
                "Chats now show the messages you typed while Claude was working. They were missing before. The chat's computer needs this version. Not yet tried in the app itself.",
                "Search finds messages you typed while Claude was working, on computers with this version. The first search after the update reads them again and may show only some results. Tested with made-up chats only.",
                "Sent tasks that aren't finished are no longer forgotten after a week. Not yet tried with real chats.",
                "Device keys also work on a home computer that uses other ports. Tried in Linux containers only, and not with a phone.",
                "If the home computer's clock was wrong, its list of devices reaches the other computers again once the clock is right. Tried in containers only.",
                "iPhone: in app 1.15, a message lost when the connection drops goes back to its message box with a note. A picture counts as added once it has arrived. Not yet tried on a phone.",
                "iPhone: in app 1.16, the chat list keeps up while many chats are busy, also on a slow connection. Not yet tried in the app itself.",
                "iPhone: in app 1.16, a message you sent stays marked as sending until it's really in the chat, and one slow read no longer opens the terminal. Not yet tried in the app itself.",
                "iPhone: in app 1.16, a budget change is saved even when you leave the page right after making it. Not yet tried in the app itself.",
            ]),
        ],
    ),
    (
        "0.9.33",
        &[
            Changed(&[
                "Server: update the home computer first and then your other computers. With this version, they tell an old home computer that you have a new one.",
                "If your home computer says another one was made home, run switchboard-node home stay on the one to keep. The other one hears of it when they reach each other or a device reaches both.",
                "If Claude's memory can't come along when you start a home folder chat fresh, Switchboard now stops first and tells you, on every system. To go on without it, start fresh again within an hour.",
                "Usage numbers more than two hours old no longer show a pace, and yesterday's no longer count as today's. When there are no newer ones, Switchboard says why if it knows.",
            ]),
            Fixed(&[
                "A backup tried out on another computer no longer stops your home computer once that one is off or out of reach. While the two reach each other, it still does. Tried in containers only.",
                "From the second start after this update, your computers keep the same port, so your devices find them again without a relay. If another program has it, the status says so. Tried in containers only.",
                "Sub-chat limits now also hold right after a start or a wake. Tried with real Claude chats in a container.",
                "When a sub-chat stops because it couldn't do something, the chat that started it is no longer told that it asked a question. Seen with real chats, but the fix was tested with stand-ins only.",
                "Windows: a chat from your home folder keeps Claude's memory when you start it fresh. Tested with a made-up home folder, not yet with a real chat.",
                "After your plan is reset early, an old usage reading no longer replaces the newer, lower one. Not yet tried on a real server.",
                "A hard limit you've reached no longer lets go because the next usage reading is one point lower. Not yet tried on a real server.",
                "macOS: when macOS may still ask about Claude Code or Codex, Switchboard tells you to open it once in Terminal, before a chat or a sign-in starts. Tried with made-up programs only.",
                "After an update that couldn't restart the app, saving settings no longer makes the window wait for the disk. Not yet tried in the app itself.",
                "New log lines no longer have a notification's title or any part of a phone's notification token. Lines already in a log stay as they are.",
            ]),
        ],
    ),
    (
        "0.9.32",
        &[
            Added(&[
                "GitHub Copilot chats on macOS and Linux. They're off until you turn them on in Settings, on a computer's page. Copilot itself was tried with a stand-in model, but never with a GitHub account.",
            ]),
            Changed(&[
                "When one of your chats starts another on Antigravity, it waits in Needs you if your Antigravity settings may let things through without asking. The check was tried with one real rule, the wait wasn't.",
                "Server: update the home computer first and then your other computers. Copilot chats need this version on both. Most fixes for switching work on each computer you've updated.",
            ]),
            Fixed(&[
                "A chat you switch to Antigravity or OpenCode has the earlier record with it, and still answers when it isn't allowed to read something. Tried on Linux with Antigravity, not with OpenCode.",
                "What you write into the note when you switch a chat stays with it on every later switch. Tried on Linux with real Claude, Codex and Antigravity chats.",
                "When you switch a chat again, its record no longer repeats what the last chat read in it. Not yet tried with real chats.",
                "When the first message after a switch can't be sent, the chat shows your own words, not Switchboard's. Not yet tried with real chats.",
                "When you switch a chat that another chat started, the starter's messages now go to the new one. In Antigravity, OpenCode and Copilot, each waits for your yes. Not yet tried with real chats.",
                "Opening a chat shows your last message more often, for example when the agent read a very long file after it. A switch's note isn't shown as your words, tested with stand-ins only.",
                "Right after you switch a chat, the board shows the new chat and not the old one. Not yet tried with real chats.",
                "A Claude chat that just woke up finds the chats it started. Before, it could be told for a few seconds that they don't exist. Not yet tried with real chats.",
                "iPhone: in app 1.14, a slow stop no longer looks as if it failed, and a new chat's first message isn't lost when the chat can't start. Not yet tried in the app itself.",
            ]),
        ],
    ),
    (
        "0.9.31",
        &[
            Changed(&[
                "Before every message, Switchboard sets Antigravity to the mode that asks, and stops the chat if it switches to one that doesn't. Your allow rules in Antigravity still count. Its Auto mode itself wasn't tried.",
                "Find in a chat searches the whole chat now, also long tool output, and says when some was only partly searched. Update the home computer and the chat's computer too. Not tried with real chats.",
            ]),
            Fixed(&[
                "Switching a chat to another agent more than once keeps what was said since the first chat. Before, only the last chat came along. Tried on Linux with real Claude, Codex and Antigravity chats.",
                "When a permission question in an Antigravity or OpenCode chat ends without you, the chat always shows in Needs you and says why. Before, some looked finished. Not yet tried with real chats.",
                "If you delete Switchboard's folder by hand, its leftover hooks no longer block your messages in Claude Code and Codex. Not yet tried with real chats.",
                "On macOS and Linux, a terminal on your own computer tells you when Ctrl+C cut off a paste.",
                "Server: a server that only its own computer can reach no longer announces itself on the home network, where other devices listed it but couldn't connect.",
                "iPhone: in app 1.13, a message that waited for an offline computer goes out when it's back, and a late card answer no longer goes to the next question. Tried in the simulator only.",
            ]),
        ],
    ),
    (
        "0.9.30",
        &[
            Added(&[
                "Set up Claude Code, Codex or Antigravity on several computers at once, and sign in to them from one. It's on a computer's page in Settings. New, and tested with made-up accounts only.",
                "Find text inside a chat or a terminal with Cmd+F, or Ctrl+Shift+F on Windows and Linux. In a very long chat, only the newest part is searched. Not yet tried with real chats.",
                "OpenCode chats on macOS and Linux. Turn them on in Settings, on a computer's page. They work with OpenCode's free models and haven't been tried with a paid provider.",
                "In New chat and the model panel you can pick a model for Antigravity and OpenCode, and how hard Antigravity thinks. Not on Windows computers yet.",
                "Windows: install and update Codex from Settings, to use it in a terminal. Not yet tried on a real Windows computer. Sign in there with codex login. Codex chats don't run on Windows computers yet.",
                "Settings, Notifications lists phones that get notifications but aren't paired, so you can remove one you no longer have.",
            ]),
            Changed(&[
                "Signing in with the browser on another computer can take 15 minutes now, not 5.",
                "Picking another model for an Antigravity chat changes that chat. Before, the app offered a new chat that had to read the transcript first.",
                "Server: update the home computer first and then your other computers. Setting up several computers from one, and OpenCode chats, need this version on both.",
            ]),
            Fixed(&[
                "Ready-made answers on a question card can't run as shell commands. One that starts with an exclamation mark is left out, and the card shows its text.",
                "Text you typed for a sleeping chat waits while the chat shows a shell line. If it starts with an exclamation mark, it stays on its card for you to copy.",
                "Text you typed for a sleeping Codex chat no longer gets stuck when there are already several lines in Codex's box.",
                "Claude chats in auto mode can start Codex chats again. If Codex refuses to start, you see why right away.",
                "You can wake a chat again right after it was put to sleep. Before, nothing happened for up to a minute.",
                "An Antigravity chat that was refused permission because answering is off now shows in Needs you.",
                "New chat asks before it starts an Antigravity chat in a folder outside the Claude folder. Before, the start failed without asking.",
                "A card waiting for your answer in a big chat that has gone cold no longer leaves out what the answer costs.",
                "Switching a chat right after a reply no longer fails because of a background command that isn't there.",
                "After a switch to Claude, or a start from a summary, your first message no longer shows a code of Switchboard's in front.",
                "You can pick an account that's missing on one computer when another one hasn't said yet if it's signed in there.",
            ]),
        ],
    ),
    (
        "0.9.29",
        &[
            Changed(&["To get the Antigravity fix, update the helper on each computer where you run its chats."]),
            Fixed(&[
                "With Antigravity CLI 1.6.4 or newer, your first message goes to Antigravity without Switchboard's note about the list. Its model could take that note for an attack, so it's now part of Antigravity's own instructions.",
            ]),
        ],
    ),
    (
        "0.9.28",
        &[
            Added(&[
                "When an Antigravity chat asks for permission, you can answer in the desktop app, also from another computer. It's off until you turn it on for each computer in Settings, Computers. Phones can't answer yet.",
                "Once that's on, anyone who can open your Switchboard can answer too. Unless it takes keys only, that includes your home network.",
                "An Antigravity chat can now put what it needs from you on its list by itself. With Antigravity plugins, or rules of your own about this, it works as before.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. Answering Antigravity needs this version on both.",
            ]),
            Fixed(&[
                "When an Antigravity chat asks for permission and the answer is no because answering is off, the chat says so after every message. A button there opens the setting.",
                "Windows: when another program has one of Switchboard's files open for a moment, the home computer waits and tries again instead of failing to save.",
            ]),
        ],
    ),
    (
        "0.9.27",
        &[
            Added(&[
                "Each chat has a list of what its agent still needs from you. Tick things off, answer or copy a command, and the agent hears it with your next message. Not on phones yet.",
                "In a Claude Code chat started with this version, the agent can add to that list itself. When a reply clearly asks you to do something, that can go on there by itself too.",
                "The board has a button for what all your chats need, and Cmd+Shift+Y opens the list.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. The list and the new rules for sleeping chats need this version on both.",
                "A sleeping chat opens right away so you can read it, and asks before it starts. Claude Code chats can also start from a summary. The phone apps don't have this yet.",
                "What you type to a chat and haven't sent is kept on the computer you typed it on, for up to 30 days.",
                "Chats sleep sooner when their computer is short of memory. They stay up while you have unsent text in the app, or while a permission or a question with buttons is open.",
                "Idle Codex chats go to sleep now too, on Mac and Linux.",
                "In the harbor, a ship with more than three sub-chats shows how many more there are on its last boat. Point at a boat to see its name.",
                "The list of sub-chats keeps your place when the one you have open disappears, and screen readers say which row you're on.",
            ]),
            Fixed(&[
                "If you signed in to Antigravity before you had Switchboard, the Gemini models now show up without pressing Check again in Accounts. That's on Mac and Linux.",
                "When you switch a chat to Antigravity, its own list no longer gets an extra empty chat.",
                "A Claude Code chat that was stopped before it answered no longer says it's working.",
                "In the evening, the harbor's beam no longer turns the water and the ships in it white.",
            ]),
            Removed(&[
                "The strip about chats that aren't in use is gone, and so is its iPhone notification. Idle chats go to sleep without it.",
            ]),
        ],
    ),
    (
        "0.9.26",
        &[
            Added(&[
                "You can switch a chat to another model from its top right corner, between Claude Code, Codex and Antigravity too. With the same agent and account, it keeps its transcript. On Windows, Codex isn't offered.",
                "A chat you switch to another agent or account starts new and reads the old transcript from a file, plus a note you can edit. Pictures don't come along.",
                "Chats can have sub-chats with any of the three agents. They sit under their chat on the board as a tree. You can start one yourself, or ask a Claude Code or Codex chat to.",
                "You're asked first if a sub-chat that a chat starts wouldn't follow the same rules, or would work in a folder outside its chat's.",
                "Codex can read all of your files on that computer without asking, even in read-only. That's also true for a Codex sub-chat that Claude starts, and you don't get an extra question about it.",
                "A chat shows up to three of its sub-chats, the ones that need you first. Show all opens a list beside the board that you can search.",
                "Models show what they're good and bad at, and when that was checked. Point at one in New chat, in Settings or when you switch.",
                "The model notes keep themselves up to date: your server looks for newer ones once a day. You can turn that off in Settings.",
                "Windows: you can start Google Antigravity chats on Windows computers too. The computer has to be linked with the Switchboard node, SSH alone isn't enough.",
                "On Mac and Linux, you can pick the Gemini model and effort of a Google Antigravity chat, also in a chat you already have.",
                "In the harbor, a sub-chat is a small boat behind the ship of the chat that started it.",
            ]),
            Changed(&[
                "Server: update the home computer first and then your other computers. Switching to another agent, sub-chats and picking a Gemini model need this version on both.",
                "Every chat shows a small shape before its title for the agent it runs on. An account's color is now a dot beside it.",
                "The app loads the chat list with much less data, which helps on slow connections.",
            ]),
            Fixed(&[
                "Enter or Space on a button beside a terminal was also typed into the terminal, where it could have answered a question. It now only presses the button.",
                "The line at the top of the board now counts chats on offline computers too, like the red number.",
                "Setup no longer moves on while your old server is still down.",
                "Check again in setup works for a computer that shows as offline.",
            ]),
        ],
    ),
    (
        "0.9.25",
        &[
            Added(&[
                "The board has a second look, a harbor. Each chat is a ship and each computer is a lighthouse. Click Harbor above the board to see it.",
                "You can install, update and sign in to Claude Code and Codex on a computer from its page in Settings. You see the command before it runs. Codex isn't offered on Windows.",
                "You can start Google Antigravity chats from the desktop app. They're off until you turn them on in Settings, on any computer's page, for all of them at once. They aren't ready on Windows yet.",
                "While Antigravity is on, setup has a card for it next to Claude Code and Codex.",
                "Setup can add several Claude Code and Codex accounts and name them and your computers. You can go back a page, and a list shows what setup did and how to undo it.",
                "You can turn and zoom the picture in setup.",
            ]),
            Changed(&[
                "Server: if you're coming from 0.9.23 or older, read the notes for 0.9.24 first. Some home computers need the install line or a settings change before they can update.",
                "Server: update the home computer first and then your other computers. A computer with an older version doesn't show Install and Update for Claude Code and Codex.",
                "Setup has a new picture, a harbor where your computers are lighthouses and your phone is a sailboat. From December to February it snows.",
            ]),
            Fixed(&[
                "Server: if your home computer loses Switchboard's data, your other computers keep their Library tools and optional settings.",
                "Server: a computer you limited to its Claude folder stays limited if the home computer loses its data.",
                "If setup fails, it says whether the server didn't start or setup didn't finish, and you can copy the installer's last lines.",
                "If you cancel signing in to an account, its tab no longer says it's done.",
                "Accounts no longer says you're signed in on a computer that hasn't said so yet.",
                "Windows: the installer opens when there's no Desktop folder, and says what's wrong when it can't start.",
            ]),
        ],
    ),
    (
        "0.9.24",
        &[
            Added(&[
                "Setup has a new look. A picture of lighthouses shows your computers and accounts as you set them up.",
                "Setup asks about each optional setting, says what it sends or changes and whether it uses your plan, and they all start off.",
                "You can run setup again from Settings > Server.",
                "Your iPhone can tell you when a chat asks something, or finishes after five minutes of work or more. Each has a switch. If you already get notifications, both are on after the update.",
                "Server: a Windows home computer can send notifications to your iPhone.",
                "Claude can send a task to a computer that's off and have it start when that computer is back on.",
                "History shows a summary of a Codex chat on the desktop, like it does for Claude chats. Codex chats you started outside Switchboard are only listed if you turn that on in Settings.",
                "Chat names can be in any language, with emoji and punctuation. The iPhone app doesn't take these yet.",
            ]),
            Changed(&[
                "Server: computer names in the bind setting of server.json no longer work, except localhost. If yours has one, replace it with the computer's address before you update. The server can also listen on IPv6 now.",
                "Server: update the home computer first and then your other computers, so a task or a busy computer isn't reported wrong.",
                "Server: if you set up your home computer from inside the Mac or Linux app, Update server fails this one time. Run the install line from the docs, under Updates, on it once.",
                "A question stays in Needs you until you answer it, dismiss it or a day passes, even after the chat goes cold.",
                "Some earlier versions turned on optional settings by mistake. The desktop app asks you once if you want to keep them on.",
                "Server: it checks that an update was signed by us before it installs it.",
                "Linux: the desktop app is now named switchboard-app, so it no longer replaces the server's switchboard command.",
            ]),
            Fixed(&[
                "If your plan is reset early, Switchboard shows the new usage, and the budget and hard limit follow it.",
                "Server: an update that fails or gets interrupted leaves you with one whole version running, the old one if the new one wasn't finished, and only one update can run at a time.",
                "Linux: from this version on, your chats keep running when the link program restarts, updates or is uninstalled. Restarting it before you install this version can still end them, and so does going back.",
                "A computer you remove stays removed, even if the hub was down, and so does a computer or phone you removed after the backup you restore. After a restore, check your list of paired computers.",
                "Running chats stay on the list and aren't stopped by mistake, even when their computer is slow, their agents are still working or your app loses its connection for a moment.",
                "A task Claude sent to another computer starts only once, keeps its schedule, and isn't called done when it ended with a question.",
                "Changes and messages for a busy chat add up to one relaunch and survive a server restart. If a move fails, you're told that your message wasn't sent.",
                "Codex chats stay on the board before their first message, after /new and when you reopen one in your own terminal. Hiding one stops it first.",
                "Linux: Codex chats on an API key start now.",
                "A terminal no longer freezes during a large paste, and tells you if the connection cut a paste off. Pastes wait while a chat reconnects, and closing a terminal that's running something asks first.",
                "Held messages reach the new chat whole, answer cards that take a while show up, and a model you picked from a long list stays picked.",
                "Turning off a setting, updating or uninstalling no longer removes your own text in CLAUDE.md, your hooks or your status line, and running setup again keeps your other server settings.",
                "A settings file that's busy for a moment is never taken for an empty one, so your folders, tools, names and hooks stay.",
                "Importing a tool to the Library shows which files go along and leaves keys out, and a downloaded project can't pull your private files or another project's memory into a chat.",
                "A pasted API key is forgotten when you cancel, Sign in works again after you close its tab, and notification text no longer shows to other users of the home computer.",
                "Uninstalling lists everything it leaves and why, and the Library drops old versions of tools that no chat uses.",
                "The app does less work when nothing changes, saves without stalling, looks for updates again soon after a check fails, and History reads a chat again after an error.",
                "Windows: no more black windows while setting up a server, a slow WSL doesn't freeze the app, and editing keys work in PowerShell and Command Prompt.",
                "Windows: installing works when your user folder has a space, an apostrophe or an accent, and uninstalling works from the app's own folder.",
                "Windows: a computer that only uses keys takes over properly after an update. This starts with the update after this one, so for this one sign out and back in.",
                "macOS and Linux: a Mac home computer can be reached away from home again, and Linux finds leftover Claude processes and stops warning about MCP servers that work.",
            ]),
        ],
    ),
    (
        "0.9.23",
        &[
            Added(&[
                "Codex chats show whether their cache is warm or cold, with the time left, like Claude chats do. Codex keeps it for 30 minutes after the last request.",
                "The board shows how much memory a running Codex chat uses, and what it's asking for when it needs a permission.",
            ]),
            Changed(&[
                "Codex models show the way Codex writes them, so gpt-6.3-astra is now GPT-6.3-Astra.",
                "\"Working for\" counts from when the turn started. Before, a Codex chat's timer started when you opened its terminal.",
            ]),
            Fixed(&[
                "History loads again. One Codex chat with a badly written time made the whole screen say it couldn't load the chats.",
                "Codex credits read 2,500 instead of 2500.0000000000.",
                "The line under a Codex terminal said \"Asks first\" on chats set to never ask. It now shows the chat's real approval setting.",
                "A Codex chat you gave permission to goes back to Working. It used to say it was waiting until the whole turn was done.",
                "Codex chats no longer mention Claude, Start fresh or claude attach where those don't apply.",
            ]),
        ],
    ),
    (
        "0.9.22",
        &[
            Added(&[
                "Share context between Claude and Codex, in Settings. Codex chats start with your CLAUDE.md files, Claude's memory and Claude skills for the folder.",
                "With it on, Claude chats start with your AGENTS.md files and Codex skills, so either agent can pick up the same request.",
                "Codex chats can use Claude in Chrome. Turn it on in the New sheet and Codex gets the same browser tools a Claude chat gets.",
            ]),
            Fixed(&[
                "The iPhone's Chats list is newest first all the way down. A chat from 8 hours ago no longer shows up under one from last week.",
            ]),
        ],
    ),
    (
        "0.9.21",
        &[Fixed(&[
            "Codex installed with npm under a Node version manager such as nvm or fnm is found now. Before, Switchboard said Codex wasn't installed on that computer.",
            "Once Codex is installed, the old \"Codex is not installed\" message goes away on its own, and the account shows whether it's signed in.",
            "A Codex chat on an account that isn't signed in now says to sign it in from Accounts, instead of opening Codex's login screen in a terminal nobody sees.",
            "A Codex chat whose turn ends in an error (a refused key, say) no longer stays busy on the board, so Stop works on it right away.",
            "Switchboard runs a Codex install that works when a computer has more than one, and asks about a Codex reply in Codex's name, not Claude's.",
        ])],
    ),
    (
        "0.9.20",
        &[
            Added(&[
                "A computer whose Claude Code sign-in has run out now says so, with how to sign in again. Before, new chats there just stopped at \"Login expired\".",
            ]),
            Fixed(&[
                "The \"Background chats start without Claude in Chrome\" warning only counts chats signed in with a Claude plan, since Claude Code doesn't offer Chrome to Silk Compute or API key chats.",
                "That warning also names the Claude Code version that missed Chrome, and goes away once a newer Claude Code is installed. Before, an old chat kept it up after every update.",
            ]),
        ],
    ),
    (
        "0.9.19",
        &[Fixed(&[
            "A long account name no longer makes an account that disappears right after it's added.",
            "A Default chat stays on Default when it continues or runs a task on another computer, even in a folder tied to another account.",
            "An account added again where a Silk Compute account was no longer talks to Silk.",
            "A custom API account works without picking a model, and its empty usage is no longer shown as an error.",
            "Signing in or saving a key reads the account's usage again at the next check. Before, an old error could stay for up to an hour.",
            "Chats on the default account never pick up Silk Compute's address or models from a Silk chat that started the launcher.",
            "A chat whose account was removed before it started now says so, instead of starting on the default account.",
            "Another account can't be renamed Default.",
            "Add account accepts a name already used on another computer, so the same account can go on a second computer by the same name.",
            "Tying or untying a folder on an account that's on several computers changes only the computer the folder is on. Before, one computer got every computer's folders.",
            "Clicking Sign in or Try again twice no longer opens two sign-in tabs, and an older sign-in tab closing no longer fails a newer try.",
            "Clicking Remove twice no longer shows an error after the account was removed. With the account on several computers, the window waits for each one.",
            "A chat on an account that isn't in the list shows that account's name in the usage chip. Before, it showed the default account's limits as \"This chat\".",
            "New chat in a folder tied to an account starts on that account when the account picked earlier was removed.",
            "An account on a custom API no longer says \"Checking limits\" forever. It shows no meters, since its API reports none.",
            "New chat drops a Claude model when the account is on Silk Compute or another API, and the other way round, so Start never sends a model the account can't use.",
            "Add account starts with an empty name each time, and opening it no longer stops another account's sign-in that's still waiting.",
            "A new account shows in Accounts right away. Before, it could take up to a minute.",
            "Replace key on an account that's on several computers saves the key on each of them and names them.",
            "iPhone: New chat drops an account that was removed since you picked it, even from a saved draft, and never sends it.",
            "iPhone: an account that's on only some computers moves New chat to one that has it, and computers without it can't be picked.",
            "iPhone: switching between two Silk Compute or two Codex accounts puts the model back to Default when the new account doesn't offer it.",
            "iPhone: Back in Profile puts UltraCode and fast mode back after trying an account that pays by credit.",
            "iPhone: an account's Sign in, Sign out, Replace key and Remove go to an online computer that has it, and say so when none can. Replace key and Remove reach every computer it's on.",
            "iPhone: an account that one computer can't run but another can no longer reads \"Not installed\".",
            "iPhone: an API key account that fails offers Replace key, not Sign in.",
            "iPhone: an account on another API with no balance to read shows no error and no \"Plan not read yet\".",
            "iPhone: when the app can't read the server's reply to Add, it finds the new account instead of offering to add it again.",
            "iPhone: a key typed for a Codex account no longer shows up in the Silk Compute key step.",
            "iPhone: a sign-in is watched for five minutes, as promised, and stops when you close the Add sheet.",
        ])],
    ),
    (
        "0.9.18",
        &[Fixed(&[
            "An account whose limits or balance have never loaded now says why, such as \"Silk Compute could not be reached.\", in place of \"Plan not read yet\".",
            "After the helper on a computer is updated, an account that failed to load tries again right away. Before, it waited half an hour.",
        ])],
    ),
    (
        "0.9.17",
        &[Fixed(&[
            "Adding an account no longer closes Switchboard. It crashed right after the new account was saved.",
            "A pasted API key stays in its field until it's saved, so a failed save can be tried again without pasting it again.",
            "Replace key works for the next chat right away. Before, a chat could still start with the old key for up to five minutes.",
            "macOS: a keychain that's locked or waiting for a password now says so, in place of \"Something went wrong\".",
            "Linux: an API key is only kept in the Secret Service. A computer without one says so and no longer keeps the key in a file.",
            "Windows: a key too long for Credential Manager gets a clear message.",
            "Server: a computer with an older helper is asked to update before it gets a Silk Compute account, which it would have set up wrong.",
            "macOS: Silk Compute's balance and model list load when the Mac's Python came from python.org without its certificates. Before, they said Silk Compute couldn't be reached.",
            "iPhone: Sign in and Sign out in Accounts work again. The app couldn't read the server's answer.",
            "iPhone: when a Codex account's key doesn't save, Add moves on to the key step and doesn't make the account twice.",
        ])],
    ),
    (
        "0.9.16",
        &[
            Added(&[
                "New chat has More options: a name, computer use on a Mac, a git worktree, a saved agent, fast mode, output style, extra instructions, and allowed and blocked tools.",
                "Codex chats can set approvals, the sandbox, web search, a worktree, a Codex profile and extra folders from New chat.",
                "Fork a Claude Code or Codex chat from its menu or details. The copy starts with the same history, and the chat it came from stays as it is.",
                "The flags panel of a running chat can turn fast mode on or off, change the output style and pick an agent.",
                "iPhone: the same More options and Codex options in New chat, Fork in a chat's menu and details, and the two missing permission modes.",
            ]),
            Changed(&[
                "Model and effort lists come from what each computer's Claude Code or Codex reports, so a new model or effort level shows up without an app update.",
                "Silk Compute accounts no longer offer UltraCode or fast mode, which only run on Claude's own models. A note on the account says when one of its models was replaced.",
                "Accounts opens on your default account's details. A quiet account says Idle, and agents with no account yet have an Add row in the account picker.",
                "The usage panel has a Refresh button, a link to manage usage on claude.ai and each account's extra usage.",
            ]),
        ],
    ),
    (
        "0.9.15",
        &[
            Added(&[
                "Accounts: run Claude Code on more than one account on a computer, such as Personal and Work. Each one has its own sign-in, chats, limits and budget.",
                "The Accounts window lists every account with its state, limits, reset times and running chats. Add account picks a name and a color, then runs Claude Code's own sign-in in a tab.",
                "New chat has an account picker beside the model. A folder tied to an account starts its chats on that account, and the picker shows a lock.",
                "Codex CLI: start Codex chats from New chat on a computer that runs Codex, and add Codex accounts that sign in with ChatGPT, a device code or an API key.",
                "Silk Compute accounts: add one with its API key. Its balance and plan show in place of the limit meters, and New chat lists its models.",
                "iPhone: each chat and the inbox show which account they run on, with its plan and week use. Tap it for every account's limits.",
                "iPhone: Settings > Accounts lists your accounts by agent, with details, sign-in, sign-out and remove.",
                "iPhone: New chat has a Profile picker, so a chat can run on another account and model.",
                "iPhone: start Codex chats by picking a Codex account under Profile, with its own model and effort. Codex accounts can be added with ChatGPT, a device code or an API key.",
                "iPhone: Silk Compute accounts. Add one with its API key, see its credit balance and plan in Accounts, Usage and the chip, and start chats on its models.",
            ]),
            Changed(&[
                "The usage chip in the header names the account the chat runs on, with its 5-hour and week meters. Other accounts that are busy or at their limit show beside it.",
                "The usage panel lists every account with its limits, reset times and chats. Budget, extra usage and use by day for each account are in the Accounts window.",
                "Server: budgets, usage and the hard limit are kept per account. A chat moved to another computer, or a task sent there, stays on its account.",
            ]),
        ],
    ),
    (
        "0.9.14",
        &[Fixed(&[
            "Server: Behind a proxy, cloudflared or Tailscale Funnel on the same machine, every caller looked local and got in. A forwarded request is now refused unless the real caller is one the server lets in.",
            "The app opens only web, mail and system settings links. A link from the server of any other kind, like a file on disk or another app's link, is refused.",
            "A small tool bundle with one huge header could make the server or a machine use gigabytes of memory. A bundle is now refused once it unpacks past the size limit.",
        ])],
    ),
    (
        "0.9.13",
        &[Fixed(&[
            "The details panel covered the right end of the \"open but not in use\" strip, hiding its Review button. The panel now starts below the strip.",
            "With Show all chats on, the Claude tag cut a card's state short, hiding a warm chat's countdown or a cold chat's cost. Such a card now says \"Good for 7:59\" or \"Resume 287k\".",
            "In a narrow window a warm card's countdown could break onto a second line beside the chat's size. The size is now left out where both do not fit.",
        ])],
    ),
    (
        "0.9.12",
        &[
            Changed(&[
                "A chat's details now open in a panel that floats over the right side of the board. Opening, closing or resizing it no longer moves or resizes the board's columns and cards.",
                "Chats started by Claude are hidden from the board and the phone lists unless Show all chats is on. One that stops at a prompt that needs you still appears.",
            ]),
            Fixed(&[
                "Opening a chat that had gone cold could run a turn by itself and rebuild its whole cache, because Claude Code sent it a restart notice. The notice is now shown without running a turn.",
                "A chat could read as warm when its cache had gone cold. Warm now follows the last reply Claude really gave and the cache lifetime that reply used.",
            ]),
        ],
    ),
    (
        "0.9.11",
        &[Fixed(&[
            "macOS: fixed chats failing to open with \"Can't read the current directory\" after an update. The helper that starts chats now notices when macOS is not letting it into a folder and replaces itself.",
        ])],
    ),
    (
        "0.9.10",
        &[Changed(&[
            "The change log is grouped into Added, Changed, Fixed and Removed, and every past entry was rewritten to be shorter.",
            "The README and the docs were rewritten for readers new to the project.",
        ])],
    ),
    (
        "0.9.9",
        &[
            Changed(&[
                "Rewrote the wording in the desktop app, both phone apps, the docs, the server and the installers to read more plainly.",
                "A chat that Switchboard pauses is now said to sleep, and it wakes up when opened.",
                "Renamed Stop idle chats to Put idle chats to sleep.",
                "Renamed Stop chats held by a leftover command to Put chats with a leftover command to sleep. Both settings work as before.",
                "The apps say computer everywhere. Some screens used to say machine.",
            ]),
            Removed(&[
                "Removed the Plan details button from the board, the main screen that lists every chat. Plan and usage are on the Week meter in the title bar and in Settings > Budget.",
            ]),
        ],
    ),
    (
        "0.9.8",
        &[
            Added(&[
                "A chat's details show a command the chat left running, under \"It had left this running\", in monospace.",
                "A chat with a Check, a note that it needs attention, shows a small check pill in the accent color.",
            ]),
            Changed(&[
                "History, the list of past chats, shows a chat that is not running under Quiet.",
                "History: the button on a chat that is not running is Open terminal, which wakes the chat up. Double-clicking the row does the same.",
                "The cleanup card, the Stop confirmation, Files and the flags panel say that a chat wakes up when opened. They used to say resume.",
                "A chat's details show Where it left off and Check as a note of their own.",
                "The Quiet column no longer shows a cold pill on every row, so names have more room.",
                "The cleanup card, which lists chats that are open but not in use, no longer lists chats that Stop idle chats will put to sleep.",
                "The cleanup card still lists chats that never sleep by themselves, such as leftover Claude sessions or a chat on a computer that cannot check a stop.",
                "A sleeping chat's tab says Quiet in its bar, as the board does.",
                "A cold chat's details say once when it went cold and no longer repeat the header.",
                "Long waits read as days and round hours, such as 3d or 12h. They used to read 72h 0m.",
                "Settings > Chats: both wait settings show their choices below their label, and every note is two lines at most.",
                "Cleanup card: a reason that is its own sentence follows a full stop after the computer's name.",
            ]),
            Fixed(&[
                "Fixed a sleeping chat's card showing white on black in a light app with a dark terminal. The card uses the terminal's colors.",
            ]),
            Removed(&[
                "Removed the Stopped filter and the Stopped label from History. A chat that is not running is listed under Quiet.",
            ]),
        ],
    ),
    (
        "0.9.7",
        &[
            Added(&["A chat that was in the middle of something shows what under Where it left off in its details."]),
            Changed(&[
                "A chat that Switchboard put to sleep looks like any quiet chat. It is sorted by last use and wakes up when opened or replied to.",
                "A chat that asked a question still says Asked, with its question.",
                "Stop is still available. It asks for confirmation, then the chat joins the quiet ones.",
                "Not now on the card for chats that are open but not in use hides the card for four hours, or until a new chat joins it.",
            ]),
            Removed(&[
                "Removed Stopped today from the board, with its count, its list and the chat that flew to it. There is no need to track which chats are running.",
                "Removed the stopped label and its reason from a sleeping chat's row, details and tab.",
                "Removed the Resume step before opening a sleeping chat.",
            ]),
        ],
    ),
    (
        "0.9.6",
        &[
            Added(&[
                "A chat put to sleep in the middle of work, or with a command left running, says so in one line in its details.",
                "A chat that finished but left a command running, such as a dev server, is put to sleep after a day. A command still in use keeps its chat running.",
                "Added Settings > Chats > Stop chats held by a leftover command, which changes that wait or turns it off.",
                "A chat that says it is working but has done nothing for a day is put to sleep.",
                "Added Settings > Chats > Show sessions started by Claude. Helper sessions that Claude left behind are now cleaned up automatically and hidden unless this is on.",
                "A chat with a scheduled task keeps running. It is looked at once a day, and its row and details say under Check why it needs attention.",
            ]),
            Changed(&[
                "A chat open in a tab is put to sleep when idle, unless its tab is in front. A tab left open used to keep its chat in memory.",
                "A tab out of sight for five minutes lets go of its chat and keeps its screen. Opening the tab brings the chat back at once.",
                "A chat that asked a question is put to sleep once its cache is cold. Answering from its card wakes it up and sends the answer.",
                "Claude sessions started outside Switchboard are labelled as such, with their command line, and are never stopped without a click.",
            ]),
            Fixed(&[
                "A tab whose chat was put to sleep no longer says Process exited or Detached. The tab stays, also when Switchboard restarts.",
            ]),
        ],
    ),
    (
        "0.9.5",
        &[
            Changed(&[
                "A finished chat is stopped 30 minutes after its cache goes cold, to free memory. The wait was 6 hours.",
                "Settings > Chats > Stop idle chats changes how long a finished chat waits before it is stopped.",
                "A stopped chat wakes up by itself when its tab is opened, a reply is sent from its card, or typing starts.",
                "Text typed into a stopped chat is sent once the chat is up. Waking a chat costs nothing until a message is sent.",
            ]),
            Fixed(&[
                "Fixed a reply sent from a card to a chat that was not running being dropped without a word.",
                "A chat that set a timer to wake itself is no longer stopped before the timer runs out.",
                "iPhone: fixed the conversation jittering between two widths, caused by a long cache label in the hidden terminal's header.",
                "Android: Send in the terminal view of a chat that is not running wakes it up and sends. The button used to do nothing.",
            ]),
            Removed(&[
                "Removed the Resume and open prompt from the desktop app and Android, since a stopped chat wakes up by itself. The iPhone app already worked this way.",
            ]),
        ],
    ),
    (
        "0.9.4",
        &[
            Changed(&["A chat that is still watching a page for comments is left running for three days."]),
            Fixed(&[
                "Fixed Stop idle chats not stopping anything. Claude Code's background writes to an unused chat counted as use. The chat's last message now decides.",
            ]),
        ],
    ),
    (
        "0.9.3",
        &[
            Added(&[
                "iPhone and Android: chats that Claude started are folded into one \"Sent by Claude\" line on Chats.",
                "iPhone and Android: Chats continues below the open chats with every earlier chat from every computer, loaded while scrolling.",
                "iPhone and Android: a queued job shows as waiting, with what it waits on and for how long. Choosing Now on a second try ends the wait.",
            ]),
            Changed(&[
                "Needs you lasts only until a chat's cache goes cold. After that the chat says \"Asked\" and sits with the quiet chats, or under Gone cold if it is big.",
                "A chat that says \"Asked\" leaves the badge, the counts and the status line. It can still be answered from its details.",
                "A held message still counts as Needs you.",
                "iPhone and Android: the app opens on Chats, not Computers.",
            ]),
            Fixed(&[
                "Fixed Start fresh, which continues a chat in a new one, hanging on a chat that left a dev server or a watcher running.",
                "A chat starts again in the folder it started in, not in a subfolder it ran cd into, where it lost its folder's computer use.",
                "Enter in the command palette always runs a row when the list changes under it.",
                "A computer's lane on the board, opened in its own window, counts only its own chats.",
                "iPhone and Android: long chats scroll more smoothly, and Chats keeps its place.",
                "iPhone and Android: selected chips and icons are readable in the dark theme.",
                "Android: Back leaves search.",
                "Server: a notification settings file that is not plain text no longer stops the server from starting.",
                "Server: an answer from a computer that is cut off part way is handled like any lost answer.",
                "Server: the notification token is renewed after the clock is set back.",
            ]),
        ],
    ),
    (
        "0.9.2",
        &[
            Added(&[
                "iPhone: Settings > Notifications says when the last notification was sent, or what is wrong and where to fix it.",
                "iPhone: Settings > Notifications can name the iPhone's own switch, a phone that never registered, or a missing or refused key on the home computer (the one that runs the server).",
                "iPhone: Send a test in Settings > Notifications sends one notification to every registered phone and reports how each went.",
            ]),
            Changed(&[
                "Server: a broken notification setup picks up its fix within a minute, without a restart. The log and the apps name what was wrong.",
            ]),
            Fixed(&[
                "Windows: changes made at the same moment to one of Switchboard's files are no longer lost or refused.",
                "Windows: a CLAUDE.md file keeps the line endings it had.",
                "Windows: a home computer keeps its terminal key across restarts. About one key in eight was thrown away, which closed open terminals.",
            ]),
        ],
    ),
    (
        "0.9.1",
        &[Fixed(&[
            "iPhone: fixed notifications turning off when the home computer, the one that runs the server, was updated to 0.9.0. The server no longer needs the Python package that was missing.",
        ])],
    ),
    (
        "0.9.0",
        &[
            Added(&[
                "Added device keys. A computer can reach the home computer (the one that runs the server) by a key instead of an address, at home or away.",
                "Connections by key are encrypted between the two computers and need nothing opened on the router.",
                "Pair a computer by making a short code or a link on the home computer and entering it on the other one.",
                "Keys are off until turned on with `switchboard keys on` or in Settings > Devices.",
                "Added Settings > Devices on the home computer. It lists the paired computers and phones, makes pairing codes, and removes or blocks a device.",
                "With keys on, each paired computer answers for its own chats while the home computer is off or out of reach. The chats stay visible, their terminals open and replies are sent.",
                "While the home computer is away, the board says what is missing and goes back by itself when it answers again.",
                "The home computer can be moved to another computer, or backed up behind a recovery code and restored, with nothing to pair again. Command line only for now.",
                "Two computers that cannot reach each other directly can meet through a relay you run. A script installs it on a small Linux server. The relay cannot read what passes through it.",
                "The installers include Python 3.13 for Switchboard's own use, so no computer needs a Python of its own.",
                "A first install links the home computer's own chats to the board with nothing to paste. `switchboard link` does it later.",
                "Added `switchboard uninstall`, which removes Switchboard from a computer. `--purge` also removes its settings and history.",
                "Windows: chat terminals and adding a computer with a code work on a home computer that runs Windows.",
            ]),
            Changed(&[
                "Listing chats on a computer with a very full temp folder is about twenty times faster.",
                "A paired computer notices the home computer coming back in about 10 seconds, not up to a minute.",
            ]),
            Fixed(&[
                "Fixed a busy computer being shown as offline after one answer slower than 15 seconds. It now takes three slow answers in a row.",
                "A home computer restored from an old backup stands down when a newer one has replaced it, so two computers never answer as home.",
                "A paired computer no longer says that no other computer can be reached while it is still asking them.",
                "Linux: a pairing code made on a computer with Docker no longer carries the address of a container or virtual machine network.",
                "A paired computer shows the home computer's current name after a rename or a move.",
            ]),
        ],
    ),
    (
        "0.8.23",
        &[
            Added(&[
                "Each summary written for Start fresh records its own usage, which is counted against what Start fresh saved.",
                "Each computer keeps a short log of fresh starts, holds and stops, with sizes and times and never chat text.",
            ]),
            Changed(&[
                "Server: requests are answered only from this computer, home and office networks, link-local addresses and Tailscale, whatever name they ask for.",
                "Server: to let another network in, add it to \"peers\" in server.json.",
                "Windows: the node, the program that links a PC to the server, starts again within seconds if it stops or is ended in Task Manager. After a restart it returns at sign-in.",
                "Refresh from several devices at once shares one round of asking the computers.",
                "Server: no longer rewrites a file to disk every 20 seconds.",
                "The costs shown for Resume and Start fresh (continuing a chat in a new one from a summary) match a month of real use, 178 fresh starts.",
                "Chats under 80k tokens are called small, up from 60k. Start fresh starts to pay above that.",
                "A prompt fired by a schedule or a loop goes to a cold chat without being held, since nobody is there to confirm it. A typed message is still held.",
                "Start fresh summaries are asked to stay under 1,000 words. A long one loads without its least needed sections. Standing instructions are never cut.",
            ]),
            Fixed(&[
                "Server: a settings or state file damaged by a power cut or a full disk is no longer taken for an empty one and overwritten.",
                "Server: a damaged file goes back to its last good copy, and the damaged one is kept beside it.",
                "Server: with no good copy, opt-in settings stay off, computers do not get their whole home folder, and a lost server.json answers this computer only.",
                "Server: chats are not stopped automatically while the list of kept chats or open tabs is lost.",
                "Server: a terminal key that was cut short is replaced instead of failing every terminal.",
                "Chat names, the list of installed tools, and the secrets file on a Linux computer without a keychain go back to their last good copy when damaged.",
                "A state file that holds the wrong kind of data no longer breaks the list of chats.",
                "The app's settings and a linked computer's link to the server go back to their last good copy, so the computer stays linked after a power cut.",
                "With no good copy of its settings, the app uses its defaults and does not save them until a setting is changed.",
                "Server: the tool library goes back to its last good copy when damaged, and a damaged list of launches is set aside and started over.",
                "Budget: two devices changing the budget at the same moment both keep their change.",
                "Budget: lifting the hard limit while it is being checked is not lost.",
                "A chat that is started, resumed or moved always gets an answer. If the helper stopped mid-request, the app says to try again at once.",
                "Server: its calls to its own hub, and each computer's calls to the server, no longer go through http_proxy, which made linked computers look offline.",
                "Text files are always read as UTF-8, so a chat title with an accent no longer fails its computer.",
                "Windows: a CLAUDE.md with accents no longer stops the setup changes halfway.",
                "CLAUDE.md is never left half-written.",
                "Server: a server that cannot read its own version no longer accepts any version as an update. Run the install line again to fix it.",
                "Start fresh was shown about 3.5 times too cheap. A new chat holds about 58k tokens of its own before its summary.",
                "A cold Resume was shown 16% too expensive.",
                "Pasted text in a message reaches the Start fresh summary, and a pasted message to a big cold chat is held like a typed one.",
            ]),
        ],
    ),
    (
        "0.8.22",
        &[
            Changed(&[
                "A chat open in a tab that ended when its computer restarted keeps its tab. The tab says why and offers Resume. Tabs of chats stopped by hand still close.",
                "The cleanup card, which suggests chats to stop, follows the same rules as Stop idle chats.",
                "The cleanup card no longer suggests a starred chat, one waiting on an answer, one that is working, or one with a held message.",
                "A chat with a held message is not stopped automatically.",
            ]),
            Fixed(&[
                "Start fresh (a new chat from a summary), Resume or Compact on several chats in a row no longer queue behind each other. A new chat or a resume starts right away.",
                "Summaries are written three at a time, not one. Each takes about 45 seconds.",
                "A large batch of Start fresh, Resume or Compact is no longer dropped for waiting too long.",
                "Every file Switchboard keeps is forced to disk before it replaces the old one. A file could come back from a power cut filled with zeros.",
                "Half-written temp files left by a power cut are cleared.",
                "Server: a phone or app that drops its connection no longer prints an error into the server's log.",
            ]),
        ],
    ),
    (
        "0.8.21",
        &[
            Added(&[
                "Added Stop idle chats. A chat that finished its reply and was left alone for 6 hours is stopped to free memory. Resume brings it back.",
                "Stop idle chats skips a chat that is working, waiting on you, starred, set to Keep running, open in a tab or terminal, or resumed within the wait.",
                "Stop idle chats also skips a chat that is running a command, a subagent or a scheduled task.",
                "Settings > Chats > Stop idle chats changes the wait or turns it off.",
                "A stopped chat cannot be reached from the Claude phone app until it is resumed.",
                "Tasks that a chat sent to another computer sit in a folded \"Sent by Claude\" line per computer, apart from your own chats.",
                "Sent by Claude tasks do not count in Needs you or the Board badge unless one is stopped at a prompt.",
                "Sent by Claude tasks are stopped two minutes after they report and move to History once the report is read.",
                "History can filter Sent by Claude tasks, and Move to my chats keeps one.",
                "macOS: at quit the log records whether the window was drawing, what macOS thought of it and the last clicks.",
            ]),
            Changed(&[
                "The usage panel shows what Claude's own usage page shows: every plan limit with its reset time and time left, and each model's weekly limit.",
                "The usage panel also shows extra usage (spent, monthly limit, left, balance) and this week by product.",
                "The usage panel says when it was updated, has Refresh, and links to claude.ai to change limits.",
                "Usage numbers come from Claude Code on one of your computers. Switchboard never reads your sign-in.",
                "Usage panel: Most used this week replaces Costly to go back to. It lists the chats that used the most since the weekly reset, with estimated shares.",
                "Settings > Context window replaces the \"Compact at 300k\" switch with a slider: 150k, 200k, 300k (recommended), 500k, or Claude Code's default.",
                "The Context window slider says what each choice keeps and costs. Context meters and the Start fresh suggestion follow it.",
                "A context window value set by hand on a computer is left alone and shown as such.",
                "The Settings sidebar is grouped into General, Chats, Claude and Machines, with Updates and About at the bottom. Every line is reachable with Tab.",
                "The helper processes behind each chat and terminal tab take about 24 MB instead of 55, and a closed tab's helpers leave sooner.",
                "Grey text is easier to read in both themes, close buttons are larger, and History rows stay two lines in a small window.",
                "An empty search says what to try, and a Library that fails to load offers Try again.",
            ]),
            Fixed(&[
                "macOS: the window keeps drawing when macOS reports it covered while in use. It could be moved but showed nothing new.",
                "Fixed a click that moved a couple of pixels being taken for a drag, so it did not switch tabs.",
                "Shell tab names are no longer cut short.",
            ]),
        ],
    ),
    (
        "0.8.20",
        &[
            Changed(&[
                "Resume, Start fresh, Compact and Continue on another computer keep the chat's flags: permission mode, extra folders, agent, extra instructions, model and Chrome setting.",
                "A flag the other computer cannot take is left out and named. A chat always resumes even if an old flag is refused.",
                "Permissions: \"Asks first\" is a choice of its own, and the empty choice reads \"Machine default\".",
                "Esc on a flags drawer with unsaved changes asks for a second press.",
                "Terminal: a program can copy to the clipboard only from the tab in view.",
                "A window that stops drawing is nudged awake and noted in the log.",
                "Cmd+W on the board with tabs open asks for a second press.",
                "Quitting asks first when one of your own shells is running a program.",
                "Tabs narrow before the tab row scrolls.",
                "Updates: the header shows Downloading with a percentage, Installing, Installs on quit or Update failed.",
                "Server: an update keeps the old server until the new one answers, and puts it back if it does not.",
                "Settings: server addresses have their own page with a field to type one.",
                "Settings: removing things asks for a second click.",
                "Settings: terminal text size is kept per computer.",
                "Settings: Add a machine counts its code down and shows the computer when it links.",
            ]),
            Fixed(&[
                "The weekly and 5-hour usage figures no longer jump between old values when an idle chat redraws.",
                "A 5-hour usage window that has ended reads as empty.",
                "A usage reading whose reset is further away than its window is long is ignored.",
                "Daily budgets set below an even pace take effect. Room is left for the rest of the week only in the last 48 hours before the weekly reset.",
                "The budget's minus and plus buttons land on whole numbers, and the usage tool's wording matches the numbers it reports.",
                "Long flag values are kept whole, and a worktree is shown as set at start.",
                "Switchboard no longer sends the same start, resume or handoff twice when a computer is slow to answer. It says the first may have gone through.",
                "Fixed \"Auto\" with flags, checks on dispatched work, and waiting for a busy chat.",
                "A linked computer that the hub stops listing stays in the list as offline, with a line on how to link it again. It used to lose its folder and name.",
                "Windows: a chat on a PC that prints in tiny bursts no longer floods the app with redraws.",
                "Large pastes into a slow program no longer end the terminal.",
                "Terminal: keys typed while a connection drops are held for a moment and sent only to the same chat.",
                "Terminal: a chat on its alternate screen keeps its scrollback across a reconnect.",
                "Single-letter shortcuts no longer fire while typing or while a menu, drawer or question is open.",
                "A finished job no longer pulls the window forward.",
                "Cancel in New chat keeps the draft.",
                "Opening the app twice during an update no longer rolls it back. A real rollback says so once and offers to try again.",
                "Settings: switches that fail to save flip back.",
                "Files: a private folder can no longer be reached under another name (different capitals, a link, or with the home folder as the Claude folder).",
                "One unreadable chat no longer blanks its computer's list.",
                "Switchboard never guesses that chats have stopped when Claude Code cannot be asked.",
                "Changes to Claude Code's settings are written safely, very long first messages are delivered by file, and old leftover state is tidied.",
                "iPhone: the app reconnects by itself when the network comes back.",
                "iPhone: tabs follow a chat that was resumed under a new id.",
                "iPhone: messages sent while connecting are queued, and returned to the box if they cannot be sent.",
                "iPhone: choice buttons work while scrolled up, Stop and dismiss does both, and rows no longer go grey on a quiet day.",
            ]),
        ],
    ),
    (
        "0.8.19",
        &[
            Added(&[
                "Added Settings > Terminal > Stop a chat when its tab closes, for chats that should stop with their tabs as before.",
            ]),
            Changed(&[
                "Closing a chat's tab (X, Cmd+W, closing its group) no longer stops the chat. Stop on the chat's card still ends it.",
            ]),
            Fixed(&[
                "Windows: updating the node, the program that links a PC to the server, no longer sets up its logon task again.",
                "Windows: Windows Defender no longer removes the node after an update. It could take the new logon task for malware, leaving the PC offline.",
                "macOS: updating the node no longer leaves it stopped when the old one is slow to quit.",
            ]),
        ],
    ),
    (
        "0.8.18",
        &[
            Added(&[
                "The log says when the window stops drawing while in use, and what each tab was doing when the app quit.",
            ]),
            Changed(&[
                "Chat tabs reopen right away at launch from what was saved last time. If the server is slow or away, they keep trying.",
                "If the server stops answering while you type, the terminal says so within a few seconds and reconnects. The keys could look dead for a minute.",
            ]),
            Fixed(&[
                "A chat printing a lot at once no longer holds back typing.",
                "A terminal that has output it has not drawn draws it and notes it in the log.",
            ]),
        ],
    ),
    (
        "0.8.17",
        &[
            Added(&[
                "A chat without screen tools can turn computer use on for itself. Switchboard sets it up for the chat's folder and relaunches the chat, which carries on.",
                "A window that stops responding for 8 seconds or more is noted in the log. On a Mac the app also saves where it was stuck.",
            ]),
            Changed(&[
                "The terminal no longer redraws every row each time a status dot pulses, so an open chat uses much less CPU.",
                "The saved copy of the board is written at most once a minute, not every second. macOS had flagged the app for writing about 2 GB a day.",
            ]),
            Fixed(&[
                "Windows: a chat running on a PC no longer flashes its cursor several times a second while Claude works.",
            ]),
        ],
    ),
    (
        "0.8.16",
        &[Changed(&[
            "The model picker is one menu built from Claude Code's own model catalog, with a line on what each model is for.",
            "A new Claude model, such as Fable 5.2, shows up in the model menu the day it ships.",
            "Older model versions that can still be pinned are under More models.",
            "The model menu is the same in the desktop app, on the iPhone and on Android.",
        ])],
    ),
    (
        "0.8.15",
        &[Added(&[
            "Windows: Turn on computer use works for a chat on a PC, so Claude can see the screen, click and type.",
            "Windows: computer use is set up with Windows-MCP for the chat's folder, installed with uv the first time.",
            "Windows: a chat's details say when the PC's desktop is disconnected, as after a Remote Desktop window is closed without signing out.",
        ])],
    ),
    (
        "0.8.14",
        &[Fixed(&[
            "Fixed Turn on computer use in a chat's details. In 0.8.13 the server stopped it with an error before the chat relaunched.",
        ])],
    ),
    (
        "0.8.13",
        &[
            Added(&[
                "Added Turn on computer use for any chat, in the chat's details on the desktop and at the top of its flags on the iPhone.",
                "macOS: Turn on computer use enables it for the chat's folder and relaunches the chat once Claude is free. The chat carries on where it was.",
                "macOS: a chat open in a terminal gets the command to run there.",
                "macOS: the first time computer use is turned on, macOS asks to allow Accessibility and Screen Recording.",
                "Windows: Turn on computer use says why it is not available.",
            ]),
            Changed(&[
                "The desktop app uses less CPU. Its breathing dots and spinners draw a few frames a second instead of every frame.",
            ]),
            Fixed(&[
                "A chat relaunched with Claude in Chrome keeps it. The chat shows Chrome on, and the next relaunch carries it over.",
                "Jobs and messages in the bottom right corner move beside the flags drawer and the chat's details instead of hiding under them.",
            ]),
        ],
    ),
    (
        "0.8.12",
        &[
            Added(&[
                "A chat's terminal shows its cache state, Warm or Cold, apart from whether it needs you.",
                "Start fresh, which continues a chat in a new one from a summary, is one click away beside the cache state. It asks first, saying what it does.",
            ]),
            Changed(&[
                "Choosing a folder looks like Finder or File Explorer: places down the side, Back, Forward and Up, a path bar and the folder's contents.",
                "New chat uses the new folder chooser for its folder and for extra folders Claude may use, on the desktop and on the iPhone.",
                "Claude Code's status line in a terminal refreshes every 15 seconds, so Warm or Cold stays right while nobody types.",
                "Quiet, the board's column for idle chats, keeps the newest 8 chats per computer.",
                "iPhone: the app opens with no chats open after it was closed, instead of reopening old tabs.",
            ]),
        ],
    ),
    (
        "0.8.11",
        &[
            Added(&[
                "Settings > Server shows whether the server and its parts are running, and updates the server with one click when a new version is out.",
                "Settings > Server can also restart the server, show its logs and copy its details for a bug report.",
                "A button at the end of the tab row lists every open tab, by group.",
            ]),
            Changed(&[
                "Quiet, the board's column for idle chats, keeps each chat to one line, up to 12 per computer from the last two days. Older ones are in History.",
            ]),
            Fixed(&[
                "A right-click on a pill or tip over a terminal no longer pastes into the terminal.",
                "Windows: terminals start reliably.",
            ]),
        ],
    ),
    (
        "0.8.10",
        &[
            Changed(&[
                "Copy and paste work the same in every terminal: selecting text copies it, and Ctrl+C copies when text is selected.",
                "Windows and Linux: Ctrl+V pastes in a terminal.",
                "A right-click in a terminal copies the selection, or pastes when nothing is selected.",
            ]),
            Fixed(&[
                "Windows: terminals on a PC start without waiting for the app to answer the Windows console's first question.",
            ]),
        ],
    ),
    (
        "0.8.9",
        &[
            Added(&[
                "The update panel has What's new.",
                "Windows and Linux: Ctrl+Shift+Q quits the app, since a terminal keeps Ctrl+Q for itself.",
                "macOS: `switchboard logs` shows the server's logs.",
            ]),
            Changed(&[
                "Updates come from Switchboard's GitHub releases, through your server. The app still checks every build's signature and SHA-256 before installing it.",
                "The setup guides open the new documentation site.",
                "Windows and Linux: Settings > Notifications says On this computer.",
            ]),
            Fixed(&[
                "A check for updates that fails says why, instead of saying this is the newest version.",
                "Windows: removing the helper from a PC also removes its logon task.",
            ]),
        ],
    ),
    (
        "0.8.8",
        &[Fixed(&[
            "Windows: adding a PC works from an ordinary PowerShell window. The node, which links the PC to the server, starts at logon without administrator rights.",
            "Windows: adding a PC again replaces a node that is still running instead of stopping at Access is denied.",
            "Add a machine downloads the node and agent of this release, not an old one that could not link.",
        ])],
    ),
    (
        "0.8.7",
        &[Fixed(&[
            "Windows: fixed finding the server on the network. A PC with several network adapters asked the wrong one.",
        ])],
    ),
    (
        "0.8.6",
        &[Fixed(&[
            "macOS: the installer's \"Eject the disk image\" works on the signed download. It used to stop before ejecting.",
            "macOS: the disk image's window has room for Finder's tab bar, so Install Switchboard no longer drops out of sight.",
            "The Switchboard name shows in its own typeface again. The bundled font was missing most letters.",
            "The server install kit keeps the terminal color schemes, and its port check ignores connections that are closing.",
        ])],
    ),
    (
        "0.8.5",
        &[Changed(&[
            "New chat starts on Auto, and its model list comes from the server: the models that Claude Code on your computers accepts.",
            "Plainer wording across the app, the setup screens and the messages from the server and the helper.",
            "macOS: a folder or the local network that macOS has not allowed says \"macOS permission not granted\".",
        ])],
    ),
    (
        "0.8.4",
        &[Fixed(&[
            "A chat open in a tab is never offered for stopping, even while Switchboard is closed or the Mac is asleep. Closing the tab makes it eligible again.",
        ])],
    ),
    (
        "0.8.3",
        &[Fixed(&[
            "Typing exit or /exit in a chat closes its tab. Claude Code's list of background agents used to open in the tab instead.",
            "Stop no longer says \"Stopped\" for a chat the server did not stop (in use again, kept, or not confirmed by Claude Code). The chat stays on its card.",
            "A background chat whose reply has finished shows as quiet, not Working, even while a server or command it started keeps running.",
            "A background chat stays Working while its subagents or commands are still writing.",
        ])],
    ),
    (
        "0.8.2",
        &[
            Added(&[
                "Rename a chat by double-clicking its terminal tab's title, or with Rename chat in the tab's right-click menu. Enter saves and Escape puts the name back.",
                "Rename a chat from the board: the pencil in the details, a double-click on the name, a card's right-click menu, or Rename chat in the palette.",
                "A chat's name shows in the tab, the board card, the details, the palette, History, the iPhone app and Claude Code's own /resume list.",
                "A name follows the chat through /clear and Start fresh (\"Your name (part 2)\") and onto copies.",
                "Clearing the name and pressing Enter goes back to the automatic one.",
            ]),
            Changed(&[
                "With many tabs, tabs shrink to their dot before the row has to scroll, and the one showing keeps its title.",
            ]),
            Fixed(&["A tab group's chip no longer slides half out of sight in a full tab row."]),
        ],
    ),
    (
        "0.8.1",
        &[Fixed(&[
            "Fixed the name field of a tab group, whose text could not be seen on the group's solid color. It is now a light box outlined in that color.",
            "The name field keeps the keyboard until Enter, Escape or a click elsewhere. The terminal used to take it away and leave the field stuck open.",
        ])],
    ),
    (
        "0.8.0",
        &[
            Added(&["Added Redraw (Cmd+Shift+R), which repaints a terminal on demand."]),
            Changed(&[
                "The server decides each chat's state once, and the board, the terminal tab and strip, the inspector and the iPhone all show that same answer.",
                "Cold now means only that the chat's cache has run out. \"Expensive\" (150k or more) is its own badge and can show with any state.",
                "When the real cache time is not known, the state says so instead of guessing.",
                "If a computer has not reported for 45 seconds, its states turn grey with \"as of 2m ago\".",
                "Stalled chats say Stalled, not Working.",
            ]),
            Fixed(&[
                "Every window and the iPhone share one terminal session per chat, so they no longer fight over its size. This ends the stray letters and doubled rows.",
                "A dropped terminal link reconnects by itself and keeps what was on screen and in scrollback.",
                "A big paste waits instead of closing the terminal.",
            ]),
        ],
    ),
    (
        "0.7.9",
        &[
            Added(&[
                "Added a Notices tray at the right of the status bar. Whatever leaves the bottom-right corner waits there, with a count of what is new.",
                "Each notice in the tray keeps its button (Resume, Open terminal, Fix), and the tray survives a restart.",
            ]),
            Changed(&[
                "Nothing leaves the tray without a confirmation: Ignore asks \"Confirm ignore\" and Clear all asks \"Confirm clear all\".",
                "The X on a setup notice sends it to the tray. Ignoring it there keeps it away.",
            ]),
        ],
    ),
    (
        "0.7.8",
        &[
            Added(&[
                "Stop on a working chat, or closing its tab, shows a card: \"Stops when its work is done\", with Stop now and Keep running.",
                "A chat that is waiting to stop says \"Stops after this work\" on its own card. Once it stops, the card offers Resume.",
                "A job that finishes while Switchboard is in the background posts a notification.",
            ]),
            Changed(&[
                "Start fresh, which continues a chat in a new one from a summary, shows a card while it waits on a busy chat.",
                "The waiting card breathes instead of spinning, counts the wait, and has Start now beside Cancel.",
                "Cancelling Start fresh says \"Nothing was changed\" in grey and goes away by itself, instead of a red \"did not finish\".",
                "Confirm stop counts 3, 2, 1, and Esc or a click anywhere else puts the button back.",
                "Stopping from the Not in use list: chats still working get their own cards instead of one vague toast, and a stopped chat's toast has Resume.",
                "Toasts have a check, warning or info mark, match the width of the cards above them, and rise into view.",
                "Toasts stay while the pointer is on them, and longer when they say more. The same message twice refreshes the one on screen.",
            ]),
        ],
    ),
    (
        "0.7.7",
        &[
            Added(&[
                "Added a setup check. Each computer's agent looks for problems that would affect a chat later, and the app reports each one once.",
                "The setup check finds MCP servers that background chats cannot start, and background chats coming up without Claude in Chrome.",
                "A setup notice has Fix when the app can repair the problem, and an X to close it. The Claude folder is trusted without asking.",
                "Finished and failed job cards, and notices, have an X in the corner to close them. A failed card's mark is now a warning sign.",
            ]),
            Changed(&[
                "Start fresh, which continues a chat in a new one from a summary, shows its spinner on the History button and on the job card while the new chat comes up.",
            ]),
            Fixed(&[
                "History: the Resume, Start fresh and Open terminal buttons grow taller to fit their notes, so a long note no longer runs into the next button.",
                "Start fresh in a folder Claude Code had not trusted yet, such as a worktree, trusts it and tries again instead of stopping with \"Workspace not trusted\".",
                "A chat launched with Claude in Chrome that came up without it (Claude Code 2.1.300 background chats) says so in its details. Its Chrome chip turns off.",
                "A starred tab shows one star, not two under the pointer. Clicking the star unstars the tab.",
                "Chats that stopped while working or waiting no longer show as Needs you.",
                "A terminal chat whose turn is over no longer shows as Working while its background commands run.",
            ]),
        ],
    ),
    (
        "0.7.6",
        &[
            Changed(&[
                "Start fresh (a new chat from a summary of the old one) or a move on a chat that is still working says \"Claude is replying. It starts once that is done.\"",
                "The waiting job has a Cancel button and no longer says \"Writing the handoff\" for minutes.",
            ]),
            Fixed(&[
                "A window that comes back on screen (uncovered, unminimized, a display waking) draws again. After 20 seconds or more away its terminals redraw.",
                "Fixed frozen terminals and leftover letters in the status line after a window was hidden.",
            ]),
        ],
    ),
    (
        "0.7.5",
        &[Changed(&[
            "Closing a chat's tab (X, Cmd+W, typing exit, closing its group) stops the chat, so nothing sits running in the background.",
            "A working chat whose tab is closed stops once its reply is done. Resume brings a stopped chat back.",
            "Chats set to Keep running, and chats open in a terminal on their own computer, are not stopped when a tab closes.",
        ])],
    ),
    (
        "0.7.4",
        &[
            Changed(&[
                "macOS: Settings > Library > Set key... on this Mac is a hidden field with Save. The value goes straight into the keychain. Other computers still show the command to run there.",
                "The command palette lists chats parked for a day or more below the working ones.",
            ]),
            Fixed(&[
                "Tabs from the last launch reopen from live data, not the saved snapshot, so a chat started since the last save keeps its tab.",
                "A terminal tab closes only on exit, Ctrl-D or Ctrl-Z. If the connection ends by itself, the tab stays and offers Reconnect.",
            ]),
        ],
    ),
    (
        "0.7.3",
        &[Fixed(&[
            "The command palette (Cmd+K, Cmd+T) keeps every row on one line. A long status ends in an ellipsis instead of squeezing the chat's name.",
            "A computer's name on the board stays on one line in a narrow window.",
        ])],
    ),
    (
        "0.7.2",
        &[Fixed(&[
            "The Working, Warm or Cold strip above a terminal and the tab's live dot show for a chat started or restarted from Switchboard, and after a /clear.",
        ])],
    ),
    (
        "0.7.1",
        &[
            Changed(&[
                "Stars stay with a chat through /clear, Start fresh, Continue and Resume. Every new part of a starred chat is starred.",
                "Unstarring any part of a chat unstars them all.",
            ]),
            Fixed(&[
                "A starred tab saved before a /clear or a fresh start reopens on the newest part of that chat at launch.",
            ]),
        ],
    ),
    (
        "0.7.0",
        &[
            Added(&[
                "Added tab groups, as in Chrome. Right-click a tab for Add to new group or Add to group. The group gets a colored chip and a line under its tabs.",
                "Click a group's chip to fold the group into a count. Right-click it to rename, pick a color, ungroup, close its tabs or move it.",
                "Drag a tab into a group to join it or out of it to leave, and drag a chip to move the whole group.",
                "Starred tabs stay at the left, outside groups.",
                "Groups are kept on the server, so every Mac shows the same ones (folding is per Mac).",
                "Board cards and the command palette show a chat's group color.",
                "Usage panel: \"Costly to go back to\" lists the 3 cold chats that would re-read the most. Click one to open it.",
                "Added Auto tools. A new chat starts with the library tools in Auto, or picked by hand (Tools: Auto | Pick).",
                "Settings > Library: each tool has Include in Auto and a one-line When to use. A chat's details say \"Tools: Auto (5)\" or \"Tools: 3 picked\".",
                "Added a usage budget in Settings > Budget: a daily share of the week (14.3% by default), an optional 5-hour cap, and an optional hard limit.",
                "The hard limit blocks new messages and stops working background chats, with Lift for today.",
                "The usage panel says \"Today 7% of 14% budget\". Today's bar and the Week chip turn amber over budget and red at the hard limit.",
            ]),
            Changed(&[
                "Usage panel: days read as a share of the weekly limit (\"Today 4%, 12% of the week so far\").",
                "Typing exit, /exit, quit or /quit and Enter in a terminal tab closes the tab, and the chat keeps running in the background.",
                "With many tabs, \"Updated\" in the header makes way first, then computer labels, then titles shrink to a few letters.",
                "A tab row that is still too full scrolls sideways and keeps the current tab in sight.",
                "The strip above an open terminal is bigger and reads as one line: \"Working, for 2m 10s\", \"Warm, cache good for 4:12\", \"Cold, next message re-reads 99k\" or what Claude needs.",
                "The terminal strip shows the context as a small meter, with \"98k of 300k context\" on the right.",
                "The Switchboard logo at the top left opens Settings, and its mark and name line up with Board and History.",
                "About shows the app's own icon above its name and version.",
                "A waiting chat's card tags a plain question \"Open question\". It said \"Reply\" next to the Answer... button.",
            ]),
            Fixed(&[
                "On a narrow window the board scrolls sideways instead of squeezing cards until names break into letters.",
                "Card buttons always show their whole label.",
            ]),
            Removed(&["Removed the plan note from the usage panel."]),
        ],
    ),
    (
        "0.6.0",
        &[
            Added(&[
                "A waiting chat's details open on a \"Needs you\" card shaped by what Claude asked.",
                "The card is one of four kinds: Choose (option buttons with assumptions to tick), Questions (one line per question), Do this, then confirm (a checklist and Done), or Fix setup (one button).",
                "Send on the \"Needs you\" card turns the answers into one message typed into the chat, once every question has an answer.",
                "Questions about you are never pre-answered.",
                "Board cards for waiting chats show what Claude needs on two lines, the kind of ask, and one button.",
                "The button on a waiting chat's card is the recommended option, Done, the fix, or Answer..., which opens the \"Needs you\" card.",
                "Added \"Restart this chat with Chrome\", which relaunches the chat with --chrome after saying what it costs.",
                "Star a chat from its tab's menu, the star on its tab, or the details sheet. Starred tabs sit at the left, and starred chats come first in the chat list.",
                "Starred tabs come back at launch even when the chat has stopped, with Resume and never by themselves.",
                "A star follows the chat into Start fresh and Continue.",
                "Each terminal tab has a live state dot: working, warm, cold or waiting.",
                "An open chat's terminal has a slim strip on top: Working, \"Warm, 4:12 left\" counting down each second, or Cold and what the next message re-reads.",
                "The Warm countdown turns amber in its last minute.",
            ]),
            Changed(&[
                "The terminal strip follows the terminal's own output, so the state no longer waits for the next poll.",
                "Terminal tabs look like tabs: a raised tab for the one showing, a thin line between the others, and room for the name, the computer and the close button.",
            ]),
            Fixed(&[
                "Long names, needs and answers wrap or end in an ellipsis instead of running into buttons.",
                "The confirm box, the usage panel and the header fit narrow windows.",
            ]),
        ],
    ),
    (
        "0.5.1",
        &[Fixed(&[
            "The details sheet's top line ends in an ellipsis when a chat's need is long, so its close and pop-out buttons stay on screen.",
        ])],
    ),
    (
        "0.5.0",
        &[
            Added(&[
                "The Week chip opens a bigger usage panel: this week as a bar per day, and tiles for the 5-hour window, this week with its pace, and the last 4 weeks.",
                "Hovering a day's bar in the usage panel shows its exact number.",
                "Terminal tabs drag to reorder. The order is saved, and Cmd+1 to 9 follow it.",
                "A tab dragged below the tab row still opens in its own window.",
                "A gear at the top right opens Settings.",
                "Waiting chats say what they need (\"Needs: confirm option 1 or 2\").",
                "The details sheet has a Reply button with the suggested answer, typed into the chat's terminal.",
            ]),
            Changed(&[
                "Light and dark are in Settings > Appearance, the View menu and Shift Cmd L.",
                "About Switchboard is its own window, with this list and Copy version info.",
                "A chat waiting more than a day is parked: a muted pill and \"Waiting 2 days\". It no longer counts toward the badge or notifications.",
            ]),
        ],
    ),
    (
        "0.4.0",
        &[Added(&[
            "Added the Tool Library, a Settings page for the skills and MCP servers you build, kept on the server and shared by every computer.",
            "Import a tool from a computer, or describe a new one and a chat builds it.",
            "Each tool shows its versions, which computers have it, and the keys it needs there. Any version can be made the latest again.",
            "Tool keys stay in each computer's keychain.",
            "The New sheet has a Tools row, with the tools that are on for every new chat already checked.",
            "A chat's details show its tools, and Attach tool adds more.",
            "Each of a computer's MCP servers has Add to library.",
        ])],
    ),
    (
        "0.3.1",
        &[Changed(&[
            "Double-clicking a stopped chat resumes it into a terminal tab, on any computer, instead of opening the Claude app.",
        ])],
    ),
    (
        "0.3.0",
        &[Added(&[
            "Terminal tabs left open come back the next time Switchboard opens.",
            "Added an About page, under Switchboard > About Switchboard.",
        ])],
    ),
    (
        "0.2.0",
        &[Changed(&[
            "Board cards show each chat's live state (working, warm or cold) instead of how it was started.",
            "New chat names say \"part 3\" for a chat's third start and \"copy\" for a resumed copy. A normal new chat has no tag.",
        ])],
    ),
];

/// "20261013193012" (the build scripts' UTC stamp) as "2026-10-13 19:30 UTC".
pub fn build_text(b: &str) -> String {
    if b.len() == 14 && b.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{} {}:{} UTC", &b[0..4], &b[4..6], &b[6..8], &b[8..10], &b[10..12])
    } else {
        b.to_string()
    }
}

fn os_arch() -> String {
    let os = match sb_core::update::platform() {
        "mac" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    };
    let arch = if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") { "Apple silicon" } else { "Intel" }
    } else if cfg!(target_arch = "aarch64") {
        "ARM"
    } else {
        "x86-64"
    };
    format!("{os}, {arch}")
}

/// The system the notes are worded for. They are written once, as a Mac says them; `note` rewords them elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub(crate) fn here() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if ui::win() {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// Phrases in the notes that name a Mac's keys, menus or apps, as written in RELEASES, with what a Windows and a
/// Linux computer call the same thing. The keys are the ones bound in view.rs and term/mod.rs: Ctrl where a Mac
/// has Cmd, Ctrl+Shift for the ones a terminal would otherwise take.
const WORDING: &[(&str, &str, &str)] = &[
    ("Cmd+W on the board", "Ctrl+W on the board", "Ctrl+W on the board"),
    ("(X, Cmd+W,", "(X, Ctrl+Shift+W,", "(X, Ctrl+Shift+W,"),
    ("looks like Finder or File Explorer", "looks like File Explorer", "looks like a file manager"),
    ("Redraw (Cmd+Shift+R)", "Redraw (Ctrl+Shift+R)", "Redraw (Ctrl+Shift+R)"),
    ("(Cmd+K, Cmd+T)", "(Ctrl+K, Ctrl+T)", "(Ctrl+K, Ctrl+T)"),
    ("Cmd+1 to 9", "Ctrl+1 to 9", "Ctrl+1 to 9"),
    ("Cmd+Shift+Y", "Ctrl+Shift+Y", "Ctrl+Shift+Y"),
    ("with Cmd+F, or Ctrl+Shift+F on Windows and Linux", "with Ctrl+Shift+F", "with Ctrl+Shift+F"),
    (
        "the View menu and Shift Cmd L",
        "the menu at the top right and Ctrl+Shift+L",
        "the menu at the top right and Ctrl+Shift+L",
    ),
    (
        "so every Mac shows the same ones (folding is per Mac)",
        "so every computer shows the same ones (folding is per computer)",
        "so every computer shows the same ones (folding is per computer)",
    ),
    ("or the Mac is asleep", "or the computer is asleep", "or the computer is asleep"),
    ("under Switchboard > About Switchboard", "in the menu at the top right", "in the menu at the top right"),
];

/// Notes about the Mac app alone (its disk image, the key field that saves into the Mac's keychain), by how they
/// start: left out on Windows and Linux. Any other note that starts "macOS:" stays everywhere: it is labelled, and
/// a Mac may be one of the computers this app looks after.
const MAC_APP_ONLY: &[&str] = &[
    "macOS: the disk image's window",
    "macOS: the installer's \"Eject the disk image\"",
    "macOS: Settings > Library > Set key... on this Mac",
];

/// One note as this system should read it, or None when it is about another system's app alone.
pub(crate) fn note(text: &str, os: Os) -> Option<String> {
    if os == Os::Mac {
        return Some(text.to_string());
    }
    if MAC_APP_ONLY.iter().any(|p| text.starts_with(p)) {
        return None;
    }
    let mut out = text.to_string();
    for (mac, win, linux) in WORDING {
        if out.contains(mac) {
            out = out.replace(mac, if os == Os::Windows { win } else { linux });
        }
    }
    Some(out)
}

/// The versions What's new lists in a build of `version`: that one and the ones before it. Notes for a version
/// this build is not yet (they are written before the number goes up) are left out. A version that cannot be read
/// hides nothing.
pub(crate) fn releases_upto(version: &str) -> impl Iterator<Item = &'static Release> {
    use sb_core::update::Ver;
    let mine = Ver::parse(version);
    RELEASES.iter().filter(move |(v, _)| match (&mine, Ver::parse(v)) {
        (Some(mine), Some(v)) => v <= *mine,
        _ => true,
    })
}

/// The notices built into the app, for a build that has no copy next to it (a dev build, the bare Linux binary).
const NOTICES: &str = include_str!("../../../packaging/THIRD-PARTY-NOTICES.txt");
const NOTICES_FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// The notices file to open: the copy shipped beside the app (Switchboard.app/Contents/Resources on a Mac, next to
/// the exe or binary elsewhere), else the built-in copy written to the cache folder.
fn notices_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let shipped = [dir.join("../Resources").join(NOTICES_FILE), dir.join(NOTICES_FILE)];
    if let Some(p) = shipped.into_iter().find(|p| p.is_file()) {
        return Some(p);
    }
    let p = sb_core::cache::default_dir()?.join(format!("{}-{NOTICES_FILE}", sb_core::version()));
    std::fs::create_dir_all(p.parent()?).ok()?;
    use std::io::Write;
    match std::fs::File::create_new(&p) {
        Ok(mut file) => {
            file.write_all(NOTICES.as_bytes()).ok()?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            sb_core::desktop_file::mark(&file, &p);
        }
        Err(_)
            if p.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == NOTICES.len() as u64)
                && std::fs::read(&p).ok().as_deref() == Some(NOTICES.as_bytes()) => {}
        Err(_) => return None,
    }
    Some(p)
}

/// Opens a file or folder with the system (Finder, Explorer, the desktop's file manager). `shots` builds only log it.
fn open_path(cx: &mut App, p: &Path) {
    #[cfg(feature = "shots")]
    {
        let _ = cx;
        eprintln!("sb-open {}", p.display());
    }
    #[cfg(not(feature = "shots"))]
    cx.open_with_system(p);
}

/// Copy diagnostics: what a bug report needs and nothing private (no server address, home folder as ~).
pub fn diagnostics(log_dir: Option<&Path>) -> String {
    let build = sb_core::update::this_build().map(build_text).unwrap_or_else(|| "development build".into());
    let mut s = format!(
        "Switchboard {}\nBuild: {build}\nRuns on: {}\nOS: {}\n",
        sb_core::version(),
        os_arch(),
        crate::logs::os_version()
    );
    let lines = log_dir.map(|d| crate::logs::tail(d, 200)).unwrap_or_default();
    if lines.is_empty() {
        s.push_str("\nNo log lines yet.\n");
    } else {
        s.push_str(&format!("\nLast {} log lines:\n", lines.len()));
        for l in lines {
            s.push_str(&crate::logs::scrub(&l));
            s.push('\n');
        }
    }
    s
}

/// Opens About, or brings it forward when it is open.
pub fn open(cx: &mut App) {
    let app = crate::state::app(cx);
    if let Some(h) = app.read(cx).about_win
        && h.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let opts = crate::files::options("About Switchboard", 460., 620., (400., 420.), cx);
    match cx.open_window(opts, |_, cx| cx.new(AboutView::new)) {
        Ok(h) => app.update(cx, |s, _| s.about_win = Some(h.into())),
        Err(e) => log::error!("could not open About: {e:#}"),
    }
}

pub struct AboutView {
    app: Entity<AppState>,
    /// The button that shows "Copied" for a moment after a copy.
    copied: Option<&'static str>,
    copy_id: u64,
}

impl AboutView {
    fn new(cx: &mut Context<Self>) -> AboutView {
        let app = crate::state::app(cx);
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        AboutView { app, copied: None, copy_id: 0 }
    }

    /// The lines Copy version info puts on the clipboard, for a bug report.
    fn info(&self, cx: &App) -> String {
        let build = sb_core::update::this_build().map(build_text).unwrap_or_else(|| "development build".into());
        let server = self.app.read(cx).core.server().unwrap_or_else(|| "not connected".into());
        format!("Switchboard {}\nBuild: {build}\nRuns on: {}\nServer: {server}", sb_core::version(), os_arch())
    }

    fn copy(&mut self, which: &'static str, cx: &mut Context<Self>) {
        self.copy_id += 1;
        let id = self.copy_id;
        if which == "diagnostics" {
            cx.spawn(async move |this, cx| {
                let text = cx.background_executor().spawn(async { diagnostics(crate::logs::dir().as_deref()) }).await;
                let _ = this.update(cx, |v, cx| {
                    if v.copy_id == id {
                        v.copied_text(which, text, cx);
                    }
                });
            })
            .detach();
        } else {
            self.copied_text(which, self.info(cx), cx);
        }
    }

    fn copied_text(&mut self, which: &'static str, text: String, cx: &mut Context<Self>) {
        let id = self.copy_id;
        crate::state::copy_text(cx, text);
        self.copied = Some(which);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1800)).await;
            let _ = this.update(cx, |v, cx| {
                if v.copy_id != id {
                    return;
                }
                v.copied = None;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AboutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let version = sb_core::version();
        let build = sb_core::update::this_build().map(build_text);
        let server = self.app.read(cx).core.server();
        let mono = |s: String| div().font_family(NUM).text_size(crate::ui::font(12.5)).text_color(t.ink2).child(s);
        let row = |label: &str, value: gpui::Div, first: bool| {
            div()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .items_center()
                .gap(px(16.))
                .when(!first, |d| d.border_t_1().border_color(t.line))
                .child(
                    div()
                        .w(px(72.))
                        .flex_none()
                        .text_size(crate::ui::font(13.))
                        .text_color(t.dim)
                        .child(label.to_string()),
                )
                .child(div().flex_1().min_w_0().flex().justify_end().child(value))
        };
        let hero = div()
            .pt(px(18.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            // The app's icon as the Dock shows it: the artwork keeps Apple's margin, so 120 px draws a ~96 px tile.
            .child(gpui::img(crate::assets::APP_ICON).flex_none().size(px(120.)).mb(px(2.)))
            .child(
                div()
                    .font_family(crate::theme::BRAND)
                    .text_size(crate::ui::font(24.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.ink)
                    .child("Switchboard"),
            )
            .child(
                div()
                    .text_size(crate::ui::font(13.))
                    .text_color(t.dim)
                    .font_features(ui::tnum())
                    .child(format!("Version {version}")),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.faint)
                    .child("Coding agents on your computers and phones."),
            );
        let facts = div()
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .flex()
            .flex_col()
            .child(row("Version", mono(version.to_string()), true))
            .child(row(
                "Build",
                match &build {
                    Some(b) => mono(b.clone()),
                    None => div().text_size(crate::ui::font(12.5)).text_color(t.faint).child("Development build"),
                },
                false,
            ))
            .child(row("Runs on", mono(os_arch()), false))
            .child(row(
                "Server",
                match &server {
                    Some(s) => mono(s.clone()),
                    None => div().text_size(crate::ui::font(12.5)).text_color(t.faint).child("Server unavailable"),
                },
                false,
            ));
        let button = |id: &'static str, icon: &'static str, label: &'static str| {
            ui::line_btn(&t, id, 32.)
                .px(px(14.))
                .text_size(crate::ui::font(13.))
                .child(ui::icon(icon, 14., t.ink2))
                .child(label)
        };
        let copy_button = |which: &'static str, label: &'static str| {
            let done = self.copied == Some(which);
            ui::line_btn(&t, which, 32.)
                .px(px(14.))
                .text_size(crate::ui::font(13.))
                .child(ui::icon(if done { "check" } else { "copy" }, 14., if done { t.warm } else { t.ink2 }))
                .child(if done { "Copied" } else { label })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy(which, cx)))
        };
        let copy = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(8.))
            .child(copy_button("version", "Copy version info"))
            .child(copy_button("diagnostics", "Copy diagnostics and logs"))
            .child(button("about-log", "folder", "Show log").on_click(|_: &ClickEvent, _, cx| {
                cx.spawn(async move |cx| {
                    let dir = cx
                        .background_executor()
                        .spawn(async {
                            let d = crate::logs::dir()?;
                            std::fs::create_dir_all(&d).ok()?;
                            Some(d)
                        })
                        .await;
                    if let Some(dir) = dir {
                        cx.update(|cx| open_path(cx, &dir));
                    }
                })
                .detach();
            }))
            .child(button("about-licenses", "file", "Open source licenses").on_click(|_: &ClickEvent, _, cx| {
                cx.spawn(async move |cx| {
                    let path = cx.background_executor().spawn(async { notices_path() }).await;
                    if let Some(path) = path {
                        cx.update(|cx| open_path(cx, &path));
                    } else {
                        log::warn!("Couldn't open the licenses. Check access to your cache folder.");
                    }
                })
                .detach();
            }));
        let mut news = div().flex().flex_col().gap(px(10.));
        let os = Os::here();
        for (v, groups) in releases_upto(version) {
            let current = *v == version;
            let mut list = div().flex().flex_col().gap(px(7.));
            let mut first = true;
            for (label, notes) in groups.iter().map(Group::parts) {
                let notes: Vec<String> = notes.iter().filter_map(|n| note(n, os)).collect();
                if notes.is_empty() {
                    continue;
                }
                // The group's name: small and quiet, with a little more room above it than between two notes.
                list = list.child(
                    div()
                        .when(!first, |d| d.mt(px(5.)))
                        .text_size(crate::ui::font(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.faint)
                        .child(label),
                );
                first = false;
                for n in notes {
                    list = list.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(9.))
                            .child(div().flex_none().mt(px(7.)).size(px(4.)).rounded_full().bg(if current {
                                t.accent
                            } else {
                                t.faint
                            }))
                            .child(
                                ui::wrap(n)
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::ui::font(13.))
                                    .line_height(relative(1.45))
                                    .text_color(t.ink2),
                            ),
                    );
                }
            }
            news = news.child(
                div()
                    .p(px(14.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if current { t.accent.alpha(0.45) } else { t.line })
                    .bg(t.panel)
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_family(NUM)
                                    .text_size(crate::ui::font(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink)
                                    .child(v.to_string()),
                            )
                            .when(current, |d| d.child(ui::tag(&t, "This version"))),
                    )
                    .child(list),
            );
        }
        let body = div()
            .id("about")
            .size_full()
            .overflow_y_scroll()
            .bg(t.bg)
            .text_color(t.ink)
            .font_family(crate::theme::UI)
            .child(
                div()
                    .px(px(22.))
                    .pb(px(26.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(hero)
                    .child(facts)
                    .child(copy)
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(crate::ui::font(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink)
                            .child("What's new"),
                    )
                    .child(news),
            );
        crate::frame::framed(window, &t, "About Switchboard", body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, MAC_APP_ONLY, Os, RELEASES, WORDING, note, releases_upto};

    fn all_notes() -> impl Iterator<Item = &'static str> {
        RELEASES.iter().flat_map(|(_, groups)| groups.iter().flat_map(|g| g.parts().1.iter().copied()))
    }

    #[test]
    fn published_notes_match_the_desktop_groups_and_words() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../CHANGELOG.md");
        let export = std::fs::read_to_string(path).unwrap();
        let mut lines = export.lines().filter(|s| !s.is_empty()).skip_while(|s| !s.starts_with("## "));
        for (version, groups) in RELEASES {
            assert!(lines.next().unwrap().starts_with(&format!("## {version} (")));
            for group in *groups {
                let (heading, notes) = group.parts();
                assert_eq!(lines.next().unwrap(), format!("### {heading}"));
                for text in notes {
                    assert_eq!(lines.next().unwrap(), format!("- {text}"));
                }
            }
        }
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn every_version_has_its_groups_in_order_and_short_notes() {
        const ORDER: [&str; 4] = ["Added", "Changed", "Fixed", "Removed"];
        for (v, groups) in RELEASES {
            assert!(!groups.is_empty(), "{v} has no notes");
            let at: Vec<usize> = groups.iter().map(|g| ORDER.iter().position(|o| *o == g.parts().0).unwrap()).collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{v}: groups out of order or repeated");
            for (label, notes) in groups.iter().map(Group::parts) {
                assert!(!notes.is_empty(), "{v}: {label} is empty");
                for n in notes {
                    assert!(n.split_whitespace().count() <= 35, "{v}: over 35 words: {n}");
                    assert!(!n.contains(['\u{2013}', '\u{2014}', '!', '\n']), "{v}: {n}");
                    assert!(n.ends_with(['.', '"']), "{v}: no full stop: {n}");
                }
            }
        }
    }

    #[test]
    fn whats_new_stops_at_the_version_that_is_running() {
        let shown = |v: &str| releases_upto(v).map(|(v, _)| *v).collect::<Vec<_>>();
        assert!(RELEASES.iter().any(|(v, _)| *v == "0.8.22"));
        let at = shown("0.8.22");
        assert_eq!(at.first(), Some(&"0.8.22"), "the running version leads");
        assert!(!at.contains(&"0.8.23") && at.contains(&"0.8.21"));
        assert_eq!(shown("0.8.19").first(), Some(&"0.8.19"));
        // A version past every note, and one that cannot be read: all of them.
        assert_eq!(shown("99.0.0").len(), RELEASES.len());
        assert_eq!(shown("dev").len(), RELEASES.len());
        // Whatever this build is, it never lists a version after its own.
        let mine = sb_core::update::Ver::parse(sb_core::version()).expect("the app's version parses");
        for (v, _) in releases_upto(sb_core::version()) {
            assert!(sb_core::update::Ver::parse(v).is_none_or(|v| v <= mine), "{v}");
        }
    }

    #[test]
    fn notes_say_ctrl_and_the_right_file_manager_off_a_mac() {
        // A Mac reads the notes as they are written.
        for n in all_notes() {
            assert_eq!(note(n, Os::Mac).as_deref(), Some(n));
        }
        // Every phrase the table rewords is still in the notes, and so is every Mac-only note.
        for (mac, win, linux) in WORDING {
            assert!(all_notes().any(|n| n.contains(mac)), "no note says {mac:?} any more");
            assert!(!win.contains("Cmd") && !linux.contains("Cmd") && !linux.contains("Explorer"));
        }
        for p in MAC_APP_ONLY {
            assert!(all_notes().any(|n| n.starts_with(p)), "no note starts {p:?} any more");
        }
        // Elsewhere: no Mac key, menu or app is named. "Mac" itself may be: a note can be about a Mac computer.
        for os in [Os::Windows, Os::Linux] {
            for n in all_notes().filter_map(|n| note(n, os)) {
                for mac in ["Cmd", "⌘", "⌥", "Finder", "View menu", "this Mac", "Switchboard > About", "disk image"]
                {
                    assert!(!n.contains(mac), "{os:?} would read {mac:?} in: {n}");
                }
            }
        }
        let folder = all_notes().find(|n| n.starts_with("Choosing a folder looks like")).unwrap();
        assert!(note(folder, Os::Windows).unwrap().starts_with("Choosing a folder looks like File Explorer: "));
        assert!(note(folder, Os::Linux).unwrap().starts_with("Choosing a folder looks like a file manager: "));
        let close = all_notes().find(|n| n.starts_with("Closing a chat's tab (X, Cmd+W, closing its group)")).unwrap();
        assert!(note(close, Os::Windows).unwrap().contains("(X, Ctrl+Shift+W, closing its group)"));
        assert_eq!(note("macOS: the disk image's window has room.", Os::Linux), None);
        assert!(note("macOS: updating the node no longer leaves it stopped.", Os::Linux).is_some());
    }

    #[test]
    fn diagnostics_have_the_version_the_os_and_the_log_tail() {
        let dir = crate::testdir::path("sb-diag");
        std::fs::create_dir_all(&dir).unwrap();
        let lines: String = (0..250).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.join(crate::logs::FILE), lines).unwrap();
        let d = super::diagnostics(Some(&dir));
        assert!(d.starts_with(&format!("Switchboard {}\n", sb_core::version())), "{d}");
        assert!(d.contains("\nOS: "), "{d}");
        assert!(d.contains("Last 200 log lines:\nline 50\n"), "{d}");
        assert!(d.ends_with("line 249\n"), "{d}");
        assert!(!d.contains("Server"), "{d}");
        assert!(super::diagnostics(None).contains("No log lines yet."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_notices_are_built_in() {
        assert!(super::NOTICES.starts_with("Third-party notices for "));
        assert!(super::NOTICES.contains("SIL Open Font License"));
    }
}
