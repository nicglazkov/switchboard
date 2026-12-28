# Keeping computers available

## Pause desktop setup

**Stop or undo** shows what has changed and which steps you can reverse. You can return to unfinished setup later. To discard unfinished choices, choose **Start over**, then **Clear choices**. Installed programs, saved changes and chats stay in place.

## Stay awake on power

In desktop **Settings > Computers**, choose a computer and turn on **Keep awake when plugged in**. It starts off. While a chat works or the server recognizes its own linked computer, the helper requests that the system stay awake. It uses more electricity. It does not wake a sleeping computer.

The helper releases the request on battery, when power is unknown or when the server stops renewing it. Mac uses caffeinate, Windows uses a system power request and Linux uses systemd-inhibit. A missing helper, power sensor or system service can prevent this from working. The switch shows what you requested.

## Use a Windows home computer

Use the standard per-user installation with scheduled tasks. Sign in to Windows and leave that account signed in. **Settings > Server > Windows home computer** shows whether the server starts at sign-in. Turning this off leaves the running server alone. To start it yourself, run `switchboard.ps1 start` from the installation folder.

Check the server version and use **Update server** or **Restart the server** when available. If the app cannot confirm the tasks, check Task Scheduler. A manual installation may need manual updates too.

- Sleep and sign-out interrupt access and alerts. A reboot requires another sign-in.
- Set tool keys on the PC that runs the tool. Windows Credential Manager keeps them for that user.
- Windows cannot always tell what a local shell is running. Expect a question before closing one.

## Install the desktop app on Debian or Ubuntu

The Debian package lets Debian and Ubuntu track dependencies, menu entries, upgrades and removal together.
The archive remains available for other distributions and for installs without administrator access.
There is no automatic apt feed. For each upgrade, download the newer package and install it with the same command.

Use the package for your processor. From the folder containing the downloaded package, run one of these commands.

| Processor | Install or upgrade |
|---|---|
| Intel or AMD 64-bit | `sudo apt install ./Switchboard-linux-x86_64.deb` |
| ARM64 | The native builder supports ARM64. The standard release only includes x86-64 until an ARM64 build and installation have been checked. |

Save local tool keys in Library with the desktop keyring unlocked. The app uses Secret Service through
libsecret-tools. It reports a failed save if the keyring is unavailable. For reduced motion the app checks
GNOME’s animation preference on open and when the board returns to the foreground.

Open **Switchboard** from the applications menu or run `switchboard-app`. Use the package manager for updates. To remove the packaged app, run `sudo apt remove switchboard`. This removes the installed program, icon and menu entry. Your chats and personal settings stay in your account.

On Linux with a working systemd user session, new chat processes can run in separate scopes. This helps them survive a helper restart. Without user scopes they start normally, without that extra protection.
