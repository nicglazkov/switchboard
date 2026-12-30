# Keeping computers available

## Pause desktop setup

**Stop or undo** shows what has changed and which steps you can reverse. You can return to unfinished setup later. To discard unfinished choices, choose **Start over**, then **Clear choices**. Installed programs, saved changes and chats stay in place.

Choose **Undo** for one change. For several changes, choose **Undo listed changes** or **Undo changes and keep server running**, then **Confirm undo**. Undo keeps chats, folders, accounts and sign-ins.

To disconnect a device paired during setup, choose **Include in undo** beside its name. Choose **Keep paired** to take it off the list. For one device use **Undo** and **Confirm undo**. For several devices use **Unpair selected devices** and **Confirm unpairing**. Earlier pairings stay.

If setup installed a new home server and could verify its files, undo the other listed changes first. Choose **Stop and back up server**, then **Confirm stop and back up**. Other devices will lose access. Switchboard renames the listed files and folders by adding `.setup-backup` to each name. It keeps their contents in the same place. Earlier installations stay in place.

If a backup stops halfway, check the remaining names and choose **Stop and back up server** again. Leave existing `.setup-backup` copies in place. If Switchboard can’t verify the files, check for changes before retrying.

## Get a computer ready

In **Settings > Computers**, choose the computer and **Preview shared setup**. [Review the files to copy](working-together.md#share-instruction-files). Check any reminders to install an agent, sign in or add keys in Library. For project dependencies, [prepare the folder](working-together.md#prepare-a-copy) separately.

## Remove the desktop app

Open **Settings > Updates** and find **Remove Switchboard from this computer**. Review what stays before continuing.

- On Mac and supported Linux installs, choose **Review app removal**. To remove the app alone, choose **Move app to Trash and quit**. Wait for the move to finish. The helper, home server, paired devices, chats, settings and keys stay in place.
- To remove helpers too, finish active chats, close terminals and check for waiting tasks on this computer first. Before moving the app, choose **Remove matching helpers**, then **Confirm helper removal**. This choice appears only for programs that match the app’s bundled copies. Check which programs are listed. Removing the link program takes out its login service and connection settings. Removing the chat helper takes out its hooks, tools and search index. Review the remaining files again before moving the app. For a packaged Linux app, use your package manager.
- On Windows, choose **Review removal**. Open Windows **Settings > Apps > Installed apps** and uninstall Switchboard. Leave the settings option off to keep your settings and home connection. Chats and the server stay.

## Stay awake on power

In desktop **Settings > Computers**, choose a computer and turn on **Keep awake when plugged in**. It starts off. While a chat works or the server recognizes its own linked computer, the helper requests that the system stay awake. It uses more electricity. It does not wake a sleeping computer.

The helper releases the request on battery, when power is unknown or when the server stops renewing it. Mac uses caffeinate, Windows uses a system power request and Linux uses systemd-inhibit. A missing helper, power sensor or system service can prevent this from working. The switch shows what you requested.

## Use a Windows home computer

Use the standard per-user installation with scheduled tasks. Sign in to Windows and leave that account signed in. **Settings > Server > Windows home computer** shows whether the server starts at sign-in. Turning this off leaves the running server alone. To start it yourself, run `powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" start` in PowerShell.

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
