# Install the Switchboard server on this Windows PC, for the person who runs it. No admin rights needed, except
# for the firewall rule it prints at the end.
#
#   powershell -ExecutionPolicy Bypass -File scripts\install\install-server.ps1      (from a copy of the repository)
#
# The hub (terminals, and linking computers with a code) and switchboard-node come ready-made: native\dist\ in the
# copy this runs from carries switchboard-hub.exe and switchboard-node.exe when it was packed with them. Nothing is
# built here. Without a hub the server reaches computers over ssh only.
#
# What it puts in place:
#   %LOCALAPPDATA%\Switchboard\app\         the server (server\, agent\sb.py, install\setup.py)
#   %LOCALAPPDATA%\Switchboard\python\      Switchboard's own Python, when the kit carries one (python\ in the kit);
#                                           this PC's own Python 3.9 or newer is used only when it does not
#   %LOCALAPPDATA%\Switchboard\switchboard-hub.exe   the hub: terminals and linked computers
#   %LOCALAPPDATA%\Switchboard\downloads\   what other computers download when you add them (sb.py, install-agent.*,
#                                           switchboard-node for each kind of computer)
#   %LOCALAPPDATA%\Switchboard\switchboard.ps1   start, stop, status, logs, setup, link, keys
# and three logon tasks with no window: SwitchboardServer (:8130), SwitchboardHub (:8132) and SwitchboardDownloads
# (:8131).
#
# An update puts everything new beside what is here first, while the server still runs. Then it stops the server,
# moves each part it replaces into %LOCALAPPDATA%\Switchboard\old and the new one into its place. When anything
# fails after that, all of it goes back and the server is started again. old is deleted once the new server answers.
#
# The first computer links itself: after the server has started, when the hub is here, this PC has no link yet and
# the server has no computers, it takes a code from its own hub and installs switchboard-node, so its own chats show
# on the board (switchboard.ps1 link --first; -NoLink skips it).
#
#   -HubBinary PATH   use this switchboard-hub.exe instead of the one in native\dist
#   -NodeDir DIR      take the switchboard-node builds for the downloads from here first, then from native\dist
#   -NoHub            skip the hub (no terminals, no linked computers; computers are reached over ssh)
#   -OtherPorts       when another program has one of the ports 8130, 8131 or 8132, use a free one in its place. Which
#                     ones is kept in ports.json in .config\switchboard, and updates use them too
#   -Ports A,B,C      use these ports for the server, the downloads and the hub
#   -NoLink           don't link this PC to its own server
#   -NoKeys           skip automatic device keys on a fresh home computer
#   -Keys             turn keys on at the end (switchboard.ps1 keys on) and print a code for the next computer.
#                     "Keys only" stays as it is: this never opens the ports again
#   -NoStart          install only
#   -Standby          install the parts a home computer needs and start nothing, now or at sign-in, so that this
#                     PC can take over as the home computer (switchboard-node home move, home restore). The same
#                     as -NoStart -NoTasks -NoLink -NoSetup.
#   -Set LIST         turn optional settings on or off, with commas between them: -Set 'ai_chat_names=on'. They're
#                     all off on a new install, and an update leaves them as they are. The names:
#                     switchboard.ps1 setup --options
#   -NoSetup          don't run first-run setup at the end
#   -Logon / -NoLogon start at sign-in or only on demand. New installs default to on demand.
#   -NoTasks          no logon tasks: nothing starts when you sign in, and switchboard.ps1 start runs every part
#                     itself, switchboard-node too. The server's tasks from an earlier install go (-Standby too). With SWITCHBOARD_BASE set to another folder and the
#                     SWITCHBOARD_ ports set, this is a second server beside the real one (they are kept in
#                     env.txt there); the helper for Claude Code and the settings still go under USERPROFILE.
#   -Uninstall        stop and remove everything this put in place (settings and history are kept)
param([switch]$NoStart, [switch]$NoSetup, [switch]$Uninstall, [switch]$DesktopRemoval, [string]$HubBinary = '', [string]$NodeDir = '',
      [switch]$NoHub, [switch]$NoLink, [switch]$Keys, [switch]$NoKeys, [switch]$NoTasks, [switch]$Standby, [string[]]$Set = @(),
      [switch]$OtherPorts, [switch]$KeepPython, [switch]$VerifyTasks, [switch]$NoLogon, [switch]$Logon, [string[]]$Ports = @())
if ($Standby) { $NoStart = $true; $NoTasks = $true; $NoLink = $true; $NoSetup = $true }
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

function Say([string]$m) { Write-Host $m }
# Runs a block with programs in it. Windows PowerShell 5 takes what a program prints as an error, and `2>` catches, for an
# error of this script, and stops at it; not in here.
function Quietly([scriptblock]$do) { $ErrorActionPreference = 'Continue'; & $do }
function Step([string]$m) { Write-Host ''; Write-Host "== $m" }
function Die([string]$m) { Write-Host "install-server: $m" -ForegroundColor Red; exit 1 }
$SetText = $Set -join ','  # -Set a=on,b=on without quotes is a list here, and one text through powershell -File
if ($SetText -and $NoStart) { Die "-Set needs the server running, so it can't go with -NoStart or -Standby." }

$Here = $PSScriptRoot
$Repo = (Resolve-Path (Join-Path $Here '..\..')).Path
$Base = if ($env:SWITCHBOARD_BASE) { $env:SWITCHBOARD_BASE } else { Join-Path $env:LOCALAPPDATA 'Switchboard' }
# Same temporary file as desktop setup undo. Leave the file in place.
$InstallLock = $null
try {
    $LockDir = Join-Path $env:LOCALAPPDATA 'Temp'
    [void][IO.Directory]::CreateDirectory($LockDir)
    $InstallLock = [IO.File]::Open((Join-Path $LockDir 'switchboard-server-install.lock'),
        [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
} catch {
    if (($_.Exception.GetBaseException().HResult -band 65535) -in 11,32,33) {
        Die 'Another install is running. Try again when it finishes.'
    }
    Say 'Undo is unavailable. Could not lock setup. Wait for this install to finish before starting another one.'
}
try {
$ReceiptTool = if ($InstallLock -and $env:SB_DESKTOP_RECEIPT_VERSION -eq '4' -and -not $env:SWITCHBOARD_BASE) {
    $env:SB_DESKTOP_RECEIPT
}
$env:SB_DESKTOP_RECEIPT = $null
$env:SB_DESKTOP_RECEIPT_VERSION = $null
$TaskStamps = @{}
function Read-SetupRecord([string]$flag) {
    $child = $null
    try {
        $child = New-Object System.Diagnostics.Process
        $child.StartInfo.FileName = $ReceiptTool
        $child.StartInfo.Arguments = $flag
        $child.StartInfo.UseShellExecute = $false
        $child.StartInfo.CreateNoWindow = $true
        $child.StartInfo.RedirectStandardOutput = $true
        foreach ($name in $TaskStamps.Keys) {
            $child.StartInfo.EnvironmentVariables["SB_SETUP_$name"] = $TaskStamps[$name]
        }
        if (-not $child.Start()) { return }
        $outputTask = $child.StandardOutput.ReadToEndAsync()
        if (-not $child.WaitForExit(15000)) { $child.Kill(); return }
        if ($child.ExitCode -eq 0 -and $outputTask.Wait(1000)) { return $outputTask.Result.Trim() }
    } catch { return }
    finally { if ($child) { $child.Dispose() } }
}
$SealReceipt = $false
$App = Join-Path $Base 'app'
$Dl = Join-Path $Base 'downloads'
$Logs = Join-Path $Base 'logs'
$Ctl = Join-Path $Base 'switchboard.ps1'
$HubExe = Join-Path $Base 'switchboard-hub.exe'
$Tasks = @('SwitchboardServer', 'SwitchboardHub', 'SwitchboardDownloads')
# A server installed with -NoTasks keeps its ports and folders in env.txt: running this again without them must not
# move it to the usual ones. A setting that is already in the environment wins (as in switchboard.ps1).
$AskedNoTasks = $NoTasks
$EnvFile = Join-Path $Base 'env.txt'
$ByHandHere = Test-Path (Join-Path $Base 'by-hand.txt')
if ($Logon -and ($NoLogon -or $NoTasks)) { throw 'Choose one startup method.' }
if (-not $Uninstall -and -not $Logon -and -not $NoTasks) {
    if ($ByHandHere) { $NoTasks = $true }
    elseif (-not $NoLogon -and -not (Test-Path $App) -and -not (Test-Path (Join-Path $Base 'app.old')) -and -not (Test-Path (Join-Path $Base 'old\app'))) {
        $NoLogon = $true
        if (-not $NoSetup -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
            $NoLogon = (Read-Host 'Start the server at sign-in so other devices can reach it? [y/N]') -notmatch '^\s*(y|yes)\s*$'
            $Logon = -not $NoLogon
        }
    }
}
# Run in this scope so a recovery can read the restored settings before restarting.
$ReadInstalledPorts = {
    $Imported = @()
    $NotedPort = if ($ByHandHere -and (Test-Path $EnvFile)) { Get-Content $EnvFile | ForEach-Object { if ($_ -match '^\s*SWITCHBOARD_PORT=(\d+)') { $Matches[1] } } | Select-Object -First 1 }
    if (($NoTasks -or ($Uninstall -and $ByHandHere)) -and (Test-Path $EnvFile)) {
        foreach ($l in Get-Content $EnvFile) {
            if ($l -match '^\s*(SWITCHBOARD_[A-Z0-9_]+)=(.*)$' -and -not (Test-Path "Env:$($Matches[1])")) {
                $Imported += $Matches[1]
                Set-Item -Path "Env:$($Matches[1])" -Value $Matches[2].Trim()
            }
        }
    }
    # The ports: from the environment, else from ports.json (server\ports.py writes it when another program had one of the
    # usual ones), else the usual ones. A server in a folder of its own has them in env.txt.
    $PortsFile = Join-Path $(if ($env:SWITCHBOARD_CONFIG_DIR) { $env:SWITCHBOARD_CONFIG_DIR } else { Join-Path $(if ($env:USERPROFILE) { $env:USERPROFILE } else { $HOME }) '.config\switchboard' }) 'ports.json'
    $KeptPorts = if (-not $env:SWITCHBOARD_BASE) { try { Get-Content -Raw -LiteralPath $PortsFile -ErrorAction Stop | ConvertFrom-Json } catch { $null } }
    function PortOf([string]$set, [string]$name, [string]$usual) {
        if ($set) { return $set }
        if ($KeptPorts -and "$($KeptPorts.$name)" -match '^\d+$') { return "$($KeptPorts.$name)" }
        return $usual
    }
    $Port = PortOf $env:SWITCHBOARD_PORT 'server' '8130'
    # The ports whose dns-sd is this server's. When a port is noted in env.txt, only that one counts; when nothing says
    # which port a server in its own folder has, none is: the usual port is the one of the real server then.
    $OurPorts = if ($NotedPort) { @($NotedPort) } elseif ($env:SWITCHBOARD_PORT) { @($env:SWITCHBOARD_PORT) } else { @() }
    if (-not $OurPorts -and -not $env:SWITCHBOARD_BASE -and (-not $ByHandHere -or (Test-Path $EnvFile))) { $OurPorts = @($Port) }
    $DlPort = PortOf $env:SWITCHBOARD_DOWNLOADS_PORT 'downloads' '8131'
    $HubPort = PortOf $env:SWITCHBOARD_HUB_PORT 'hub' '8132'
}
. $ReadInstalledPorts
# The version in a server's folder ('' when it does not say), and whether a server answers here within some seconds.
function VersionOf([string]$dir) {
    $l = Get-Content -LiteralPath (Join-Path $dir 'VERSION') -ErrorAction SilentlyContinue | Select-Object -First 1
    return ("$l".Trim() -split '\s+')[0]
}
function Answers([int]$seconds, [string]$at = $Port) {
    foreach ($i in 1..$seconds) {
        try { Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$at/api/summary" -TimeoutSec 2 | Out-Null; return $true } catch { if ($i -lt $seconds) { Start-Sleep 1 } }
    }
    return $false
}
$Wait = if ($env:SWITCHBOARD_INSTALL_WAIT) { [int]$env:SWITCHBOARD_INSTALL_WAIT } else { 60 }  # (for this script's own tests)
# Runs switchboard.ps1 and returns what it printed, a line each; $script:Rc is how it ended.
function Ctl-Out([string[]]$a) {
    $old = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    $controller = if ($a[0] -eq 'stop') { Join-Path $Here 'switchboard.ps1' } else { $Ctl }
    try { $out = @(& powershell -NoProfile -ExecutionPolicy Bypass -File $controller @a 2>&1 | ForEach-Object { "$_" }); $script:Rc = $LASTEXITCODE } catch { $out = @("$_"); $script:Rc = 1 }
    $ErrorActionPreference = $old
    return $out
}
# What a logon task runs: its programs and what they are given, or '' when it is missing or could not be read. From the
# scheduler itself: schtasks prints ? for letters the console's code page has not got. Read as XML: an apostrophe or an &
# in a path is written another way there.
function Task-Runs([string]$name) {
    try {
        $s = New-Object -ComObject Schedule.Service
        $s.Connect()
        $x = [string]$s.GetFolder('\').GetTask($name).Xml
    } catch {
        try { $x = @(Quietly { schtasks /Query /TN $name /XML 2>$null }) -join "`n" } catch { $x = '' }
    }
    try { return [string]([xml]$x.Trim()).DocumentElement.Actions.InnerText } catch { return $x }
}
function HasTask([string]$name) { try { Quietly { schtasks /Query /TN $name 2>$null | Out-Null }; return ($LASTEXITCODE -eq 0) } catch { return $false } }
# Stops the server, and the dns-sd it started to announce itself, which keeps app in use. switchboard.ps1 stops both, but
# the one on this PC may be from before it did.
function StopServer {
    $srvProcs = @()
    if (-not $OurPorts) {
        try {
            $srvPath = Join-Path $App 'server\server.py'
            $srvProcs = @(Get-CimInstance Win32_Process -Filter "Name = 'python.exe' OR Name = 'pythonw.exe'" |
                Where-Object { $_.CommandLine -and $_.CommandLine -match ('(?:^|\s)(?:"' + [regex]::Escape($srvPath) + '"|' + [regex]::Escape($srvPath) + ')(?=\s|$)') })
        } catch { $srvProcs = @() }
    }
    if (Test-Path $Ctl) {
        # Use the installer kit's controller and this installation's port while stopping.
        $savedPort = $env:SWITCHBOARD_PORT
        try {
            if ($NotedPort) { $env:SWITCHBOARD_PORT = $NotedPort }
            Ctl-Out @('stop') | Out-Null
        } finally { $env:SWITCHBOARD_PORT = $savedPort }
    }
    try {
        if ($OurPorts) {
            foreach ($p in $OurPorts) {
                Get-CimInstance Win32_Process -Filter "Name = 'dns-sd.exe'" | Where-Object { $_.CommandLine -like "* _switchboard._tcp local $p url=*" } |
                    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
            }
        } elseif ($srvProcs) {
            Get-CimInstance Win32_Process -Filter "Name = 'dns-sd.exe'" | Where-Object {
                $d = $_
                $d.CommandLine -like '* _switchboard._tcp local * url=*' -and ($srvProcs | Where-Object {
                    $d.ParentProcessId -eq $_.ProcessId -and ($_.CreationDate -and $d.CreationDate -and $d.CreationDate -gt $_.CreationDate)
                })
            } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        }
    } catch { }
}

if ($Uninstall) {
    if ($DesktopRemoval) {
        if (-not $InstallLock -or $env:SWITCHBOARD_BASE -or $ByHandHere -or
            -not (Test-Path -LiteralPath (Join-Path $App 'server\server.py')) -or
            ((Get-Item -LiteralPath $Base).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Die 'Could not confirm this installation. Close any other setup and try again.'
        }
        $RemovalFailed = $false
    }
    StopServer
    # A server in a folder of its own, that no logon task starts, may have the real one beside it: only its folder
    # goes, and this copy's switchboard.ps1 knows how (the one in that folder may be older).
    if ($env:SWITCHBOARD_BASE -and (Test-Path (Join-Path $Base 'by-hand.txt'))) {
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Here 'switchboard.ps1') uninstall --yes
        exit $LASTEXITCODE
    }
    # What this leaves, from the same list as `switchboard.ps1 uninstall` (server\leftovers.py). It only looks. Read
    # now, while Switchboard's own Python is still here to read it with.
    $Stays = @()
    $Tool = @((Join-Path $Repo 'server\leftovers.py'), (Join-Path $Base 'app\server\leftovers.py')) | Where-Object { Test-Path $_ } | Select-Object -First 1
    $ToolPy = (Get-Content (Join-Path $Base 'python.txt') -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($Tool -and $ToolPy) {
        $look = @($Tool, 'sweep', '--server-only', '--os', 'windows')
        if (Test-Path (Join-Path $Base 'switchboard-node.exe')) { $look += '--node' }
        try { $Stays = @(Quietly { & $ToolPy @look 2>$null }) } catch { $Stays = @() }
    }
    if ($Stays.Count -and $Stays[-1] -eq 'ok') { $Stays = @($Stays | Where-Object { $_ -like "left`t*" } | ForEach-Object { $_.Substring(5) }) }
    else { $Stays = @("$HOME\.config\switchboard  settings and keys", "$HOME\.local\share\switchboard  history and logs", 'Not every place could be checked: that needs Python 3.') }
    # Only the logon tasks that start this folder's server: a second server in another folder has the same names.
    foreach ($t in $Tasks) {
        $x = Task-Runs $t
        if ($x.IndexOf($Base.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase) -lt 0) {
            if ($x) { $Stays += "the logon task $t, which starts something else than this server." }
            elseif (HasTask $t) { $RemovalFailed = $true; $Stays += "the logon task $t, which could not be read. Look in Task Scheduler." }
            continue
        }
        Quietly { schtasks /Delete /TN $t /F 2>$null | Out-Null }
        if ($LASTEXITCODE -ne 0) { $RemovalFailed = $true; $Stays += "the logon task $t, which could not be removed. Remove it in Task Scheduler." }
    }
    # A switchboard-node on this PC lives in the folder the server is in, but this installer did not put it there:
    # it is what links a computer to a server, and that server may be another one. It goes with the server only
    # when node.json says its hub is this PC (unsure counts as no). Otherwise its files are the one thing left in
    # the folder, so the PC stays linked.
    $NodeExe = Join-Path $Base 'switchboard-node.exe'
    $NodeNote = @()
    $KeepNode = $false
    if (Test-Path $NodeExe) {
        $Here = $false
        try {
            $cfg = if ($env:SWITCHBOARD_NODE_CONFIG) { $env:SWITCHBOARD_NODE_CONFIG } else { Join-Path $HOME '.config\switchboard\node.json' }
            $hub = [string](Get-Content -Raw $cfg | ConvertFrom-Json).hub
            $h = ($hub -replace '^[a-zA-Z]+://', '') -replace '/.*$', ''
            if ($h -match '^\[([^\]]+)\]') { $h = $Matches[1] } elseif (($h -split ':').Count -eq 2) { $h = ($h -split ':')[0] }
            $h = $h.ToLower()
            $mine = @('localhost', '::1', $env:COMPUTERNAME, [System.Net.Dns]::GetHostName())
            $mine += [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() |
                ForEach-Object { $_.GetIPProperties().UnicastAddresses } | ForEach-Object { ($_.Address.ToString() -split '%')[0] }
            $Here = $h -and (($h -like '127.*') -or (($mine | Where-Object { $_ } | ForEach-Object { $_.ToLower() }) -contains $h))
        } catch { $Here = $false }
        if ($DesktopRemoval -and $Here -and $hub -eq "127.0.0.1:$HubPort") {
            # Keep node.json with the other settings. The hub remembers this PC, so a fresh
            # pairing would leave the old registration offline. Stop only this installation.
            $launcher = Join-Path $Base 'switchboard-node.vbs'
            $action = Task-Runs 'SwitchboardNode'
            if ($action -and $action -eq ('wscript.exe"' + $launcher + '"')) {
                Quietly { schtasks /End /TN SwitchboardNode 2>$null | Out-Null }
                schtasks /Delete /TN SwitchboardNode /F | Out-Null
                if ($LASTEXITCODE -ne 0) { Die 'Could not remove the link program sign-in task.' }
            } elseif ($action -or (HasTask 'SwitchboardNode')) {
                Die 'The link program sign-in task could not be verified. It was left alone.'
            }
            Set-Content -LiteralPath (Join-Path $Base 'restore-home.link') -Value 'local' -Encoding unicode
            Get-CimInstance Win32_Process -Filter "Name = 'switchboard-node.exe'" |
                Where-Object { $_.ExecutablePath -eq $NodeExe } |
                ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
            Remove-Item -LiteralPath $launcher, $NodeExe -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $NodeExe) { $RemovalFailed = $true }
        } elseif ($Here -and -not $DesktopRemoval) {
            $out = @()
            try { $out = @(Quietly { & $NodeExe uninstall 2>&1 | ForEach-Object { "$_" } }) } catch { $out += "$_" }
            $NodeNote += 'This PC was linked to its own server with switchboard-node, which took itself out too:'
            $NodeNote += $out | ForEach-Object { "  $_" }
        } else {
            $KeepNode = $true
            $NodeNote += 'This PC is still linked to a Switchboard server as one of its computers: switchboard-node was left'
            $NodeNote += "as it is, in $Base. To remove that too, run: `"$NodeExe`" uninstall"
        }
    }
    # Switchboard's own Python stays while the helper for Claude Code is still here and runs with it.
    $KeepPy = (Test-Path (Join-Path $HOME '.claude\switchboard\sb.py')) -and (Test-Path (Join-Path $Base 'python'))
    # A folder named in SWITCHBOARD_BASE may have been there before: only what an install puts in one goes.
    $Names = if ($DesktopRemoval) {
        # Keep unrelated files, logs, backups and the helper's runtime.
        @('app', 'downloads', 'python', 'python.txt', 'first-home.pending', 'switchboard.ps1',
          'SwitchboardServer.vbs', 'SwitchboardHub.vbs', 'SwitchboardDownloads.vbs', 'switchboard-hub.exe')
    } elseif ($env:SWITCHBOARD_BASE) {
        @('app', 'app.old', 'app.new', 'downloads', 'logs', 'python', 'python.old', 'python.new', 'python.bad', 'python.txt', 'old', 'new', 'bad', 'by-hand.txt',
          'env.txt', 'update', 'uninstall', 'Switchboard*.vbs', 'switchboard.ps1', 'switchboard-hub.exe*', 'switchboard-node.exe',
          'switchboard-node.*.old', 'switchboard-node.vbs', 'switchboard-node-task.xml')
    } else { @('*') }
    Get-ChildItem -Force $Base -ErrorAction SilentlyContinue |
        Where-Object { $n = $_.Name; ($Names | Where-Object { $n -like $_ }) -and -not ($KeepNode -and $n -like 'switchboard-node*') -and -not ($KeepPy -and $n -eq 'python') } |
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    if (-not (Get-ChildItem -Force $Base -ErrorAction SilentlyContinue)) { Remove-Item -Force $Base -ErrorAction SilentlyContinue }
    if ($KeepPy) { $Stays += "$(Join-Path $Base 'python')  Switchboard's own Python, which the helper still uses" }
    if ($DesktopRemoval -and ($RemovalFailed -or (Test-Path -LiteralPath $App) -or (Test-Path -LiteralPath $HubExe))) {
        Die 'Some home computer files or tasks are still in use. Restart this PC and check Settings.'
    }
    Say 'Switchboard is removed from this PC.'
    if ($Stays.Count) {
        Say 'Left on this PC:'
        foreach ($l in $Stays) { Say "  $l" }
        Say 'Settings and history are kept in case you install it again.'
    }
    foreach ($l in $NodeNote) { Say $l }
    exit 0
}

if (-not (Test-Path (Join-Path $Repo 'server\server.py')) -or -not (Test-Path (Join-Path $Repo 'agent\sb.py'))) {
    Die 'run this from a full copy of the Switchboard repository (no server\ or agent\ next to it).'
}

# ---------------------------------------------------------------- putting back what an update replaced
$Old = Join-Path $Base 'old'            # what this run replaced, until the new server has answered
$HadList = Join-Path $Old 'had.txt'     # there: old holds a server to go back to. The names of what there was,
                                        # and *running when that server ran (a standby does not)
$Bad = Join-Path $Base 'bad'            # what did not work, moved out of the way
$New = Join-Path $Base 'new'            # the new parts, made ready while the server runs
$Items = @('app', 'python', 'downloads', 'switchboard-hub.exe', 'switchboard.ps1', 'python.txt', 'env.txt', 'by-hand.txt',
           'SwitchboardServer.vbs', 'SwitchboardHub.vbs', 'SwitchboardDownloads.vbs', 'SwitchboardNode.vbs')
$Tries = 10
# Moves a file or folder. A program that was stopped a moment ago, or antivirus, may hold it a little longer: ask a
# few times. Never onto something that is there. Not Move-Item: when a file in a folder is open, that copies and deletes,
# and half of the folder ends up in each place. This moves all of it or nothing, and a file too.
function MoveTo([string]$from, [string]$to) {
    foreach ($i in 1..$Tries) {
        try {
            if (Test-Path -LiteralPath $to) { throw "$to is in the way" }
            [IO.Directory]::Move($from, $to)
            return
        } catch { if ($i -eq $Tries) { throw }; Start-Sleep 1 }
    }
}
function SetAside([string]$name) {
    $cur = Join-Path $Base $name
    if (Test-Path -LiteralPath $cur) { MoveTo $cur (Join-Path $Old $name) }
}
# Everything in old goes back to its place, and what there was not before goes. $true when all of it did. When it did
# not, old and its list stay, and the next run starts here.
function PutBack {
    $had = @(Get-Content -LiteralPath $HadList)
    $all = $true
    foreach ($n in $Items) {
        $cur = Join-Path $Base $n
        $was = Join-Path $Old $n
        try {
            $back = Test-Path -LiteralPath $was
            if ((Test-Path -LiteralPath $cur) -and ($back -or $had -notcontains $n)) {
                New-Item -ItemType Directory -Force $Bad | Out-Null
                MoveTo $cur (Join-Path $Bad ([guid]::NewGuid().ToString('N')))
            }
            if ($back) { MoveTo $was $cur }
        } catch { $all = $false; Say "$n could not be put back ($($_.Exception.Message))" }
    }
    # A killed update can leave ports.json and the saved addresses on the new
    # ports, even though the old scripts now name the previous ports again.
    $restore = $had | Where-Object { $_ -like '*ports=*' } | Select-Object -First 1
    if ($all -and $restore) {
        $script:PortsBack = $false
        try {
            if ($env:SWITCHBOARD_BASE -or $restore -notmatch '^\*ports=(\d+,\d+,\d+)\|(.*)$' -or $Matches[2] -ne $PortsFile) {
                throw 'Check ports.json and run the installer with the same settings as before.'
            }
            $previous = $Matches[1]
            $exe = Get-Content -LiteralPath (Join-Path $Base 'python.txt') -ErrorAction Stop | Select-Object -First 1
            & $exe -B (Join-Path $Repo 'server\ports.py') save $previous | Out-Null
            if ($LASTEXITCODE -ne 0) { throw 'Check ports.json before continuing.' }
            $script:PortsBack = $true
        } catch { Say "Could not restore the previous ports. $($_.Exception.Message)"; return $false }
    }
    if ($all) { Remove-Item -LiteralPath $HadList -Force }
    if ($all) { Remove-Item -LiteralPath $Old, $Bad -Recurse -Force -ErrorAction SilentlyContinue }
    return $all
}
$StillOld = "The server from before could not be put back, because a file is in use. It is kept in $Old. Restart this PC and run this again: that puts it back first."
$Again = $false  # a server that ran before a killed update was started again
if (Test-Path -LiteralPath $HadList) {
    Say 'The last update stopped before it finished. The server from before it is put back first.'
    $Again = @(Get-Content -LiteralPath $HadList) -contains '*running'
    StopServer
    $PortsBack = $true
    if (-not (PutBack)) {
        if (-not $PortsBack) { Die 'Check ports.json and run the installer again to finish restoring the previous addresses.' }
        Die $StillOld
    }
    # Re-read settings restored by PutBack. Explicit shell overrides still win.
    foreach ($n in $Imported) { Remove-Item -Path "Env:$n" -ErrorAction SilentlyContinue }
    $ByHandHere = Test-Path (Join-Path $Base 'by-hand.txt')
    $NoTasks = $AskedNoTasks -or ($ByHandHere -and -not $Logon -and -not $NoLogon)
    . $ReadInstalledPorts
    if ($Again) { Ctl-Out @('start') | Out-Null }
}

# (the same, left by a version of this script that called it app.old)
if (-not (Test-Path $App) -and (Test-Path (Join-Path $Base 'app.old'))) { MoveTo (Join-Path $Base 'app.old') $App }

# ---------------------------------------------------------------- what this PC has
Step 'Checking this PC'
# Switchboard's own Python, in %LOCALAPPDATA%\Switchboard\python. An archive is unpacked beside it (python.new) and
# tried, and moved into place with the server; one that is here already and is the same build (its .pin) is kept as it
# is. When the folder cannot be replaced because a program still runs from it, the one that is here stays.
$OwnPy = Join-Path $Base 'python'
function PyRuns([string]$exe) {
    try { Quietly { & $exe -c 'import sys, ssl, hashlib; sys.exit(0 if sys.version_info >= (3, 9) else 1)' 2>$null | Out-Null }; return ($LASTEXITCODE -eq 0) } catch { return $false }
}
$NewPy = $false
function OwnPython([string]$archive, [string]$pin) {
    $exe = Join-Path $OwnPy 'python.exe'
    $has = (Test-Path $exe) -and (PyRuns $exe)
    $same = $has -and ((Get-Content (Join-Path $OwnPy '.pin') -ErrorAction SilentlyContinue | Select-Object -First 1) -eq $pin)
    if ($same) { return $exe }
    if ((Get-FileHash -Algorithm SHA256 $archive).Hash.ToLower() -ne $pin.ToLower()) { Die 'Python for this PC did not match its checksum; nothing was changed.' }
    $new = "$OwnPy.new"
    Remove-Item -Recurse -Force $new -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $new | Out-Null
    Quietly { & tar.exe -xzf $archive -C $new --strip-components 1 2>$null | Out-Null }
    if ($LASTEXITCODE -ne 0 -or -not (PyRuns (Join-Path $new 'python.exe'))) {
        Remove-Item -Recurse -Force $new -ErrorAction SilentlyContinue
        if ($has) { return $exe }
        Say "(Switchboard's own Python does not run on this PC, so this PC's own is used.)"
        return $null
    }
    Set-Content -Path (Join-Path $new '.pin') -Value $pin -Encoding ascii
    $script:NewPy = $true
    return (Join-Path $new 'python.exe')
}
function PinOf([string]$sums, [string]$name) {
    foreach ($l in ($sums -split "`n")) {
        $p = $l.Trim() -split '\s+', 2
        if ($p.Count -eq 2 -and $p[1].TrimStart('*') -eq $name) { return $p[0] }
    }
    return $null
}
$Py = $null
$KitPy = Join-Path $Repo 'python\python-windows-x86_64.tar.gz'
if (-not $KeepPython -and (Test-Path $KitPy) -and [Environment]::Is64BitOperatingSystem) {
    $pin = PinOf (Get-Content -Raw (Join-Path $Repo 'python\SHA256SUMS') -ErrorAction SilentlyContinue) 'python-windows-x86_64.tar.gz'
    if ($pin) {
        $Py = OwnPython $KitPy $pin
    }
} elseif ((Test-Path (Join-Path $OwnPy 'python.exe')) -and (PyRuns (Join-Path $OwnPy 'python.exe'))) { $Py = Join-Path $OwnPy 'python.exe' }
if (-not $Py -and $env:SB_GUIDED_HOME -eq '1') {
    Die 'The included Python could not start. Check free space and Windows Security, then retry setup.'
}
foreach ($c in @('python', 'py')) {
    if ($Py) { break }
    $cmd = Get-Command $c -ErrorAction SilentlyContinue
    if (-not $cmd) { continue }
    $a = @(); if ($c -eq 'py') { $a = @('-3') }
    # (no double quotes in what Python is given: Windows PowerShell 5 drops them on the way to a program)
    try { $v = Quietly { & $cmd.Source @a -c 'import sys; print(sys.version_info[0] * 100 + sys.version_info[1])' 2>$null } } catch { $v = $null }
    if ("$v" -match '^\d+$' -and [int]"$v" -ge 309) {
        # (as base64: a path with letters outside plain English comes back wrong through a pipe)
        $Py = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String((& $cmd.Source @a -c 'import base64, sys; print(base64.b64encode(sys.executable.encode()).decode())').Trim()))
        break
    }
}
if (-not $Py) {
    Say 'Python 3 is not installed. Switchboard''s server is a Python program (3.9 or newer, nothing else to add).'
    Say 'Install it with:  winget install -e --id Python.Python.3.12'
    Say 'then open a new PowerShell and run this again.'
    exit 1
}
Say "Python at $(if ($NewPy) { Join-Path $OwnPy 'python.exe' } else { $Py })"
# The app may have displayed a cached status. Verify ownership and the requested
# startup state again before replacing any files or tasks.
if ($VerifyTasks) {
    $expected = if ($NoLogon) { 'False' } else { 'True' }
    $check = 'import runpy,sys; sys.exit(str(runpy.run_path(sys.argv[1])[''login'']()) != sys.argv[2])'
    & $Py -I -B -c $check (Join-Path $Repo 'server\winhome.py') $expected
    if ($LASTEXITCODE -ne 0) { Die 'Could not verify the Windows sign-in tasks. Check Task Scheduler.' }
}
$Tz = try { [TimeZoneInfo]::Local.Id } catch { 'UTC' }
# Windows names its zones its own way; Python wants IANA names. .NET 6+ converts, Windows PowerShell 5 does not.
$Iana = $null
try { $tmp = $null; if ([TimeZoneInfo]::TryConvertWindowsIdToIanaId($Tz, [ref]$tmp)) { $Iana = $tmp } } catch { }
if (-not $Iana) { $Iana = 'UTC'; Say "Time zone: $Tz has no IANA name here; using UTC for the weekly usage days." } else { Say "Time zone $Iana" }
# Where the hub comes from: given (-HubBinary), or the ready-made one next to the server. None: no hub.
$HubSrc = $null
if (-not $NoHub) {
    if ($HubBinary) {
        if (-not (Test-Path $HubBinary)) { Die "there is no hub at $HubBinary." }
        $HubSrc = (Resolve-Path $HubBinary).Path
    } elseif (Test-Path (Join-Path $Repo 'native\dist\switchboard-hub.exe')) { $HubSrc = Join-Path $Repo 'native\dist\switchboard-hub.exe' }
}
if ($HubSrc) { Say 'The hub is here (terminals, and linking computers with a code)' }
elseif ($NoHub) { Say 'The hub is skipped (-NoHub): no terminals, and computers are added over ssh' }
elseif (Test-Path $HubExe) { Say 'This copy has no switchboard-hub.exe, so the hub that is installed stays as it is' }
else {
    Say 'This copy has no switchboard-hub.exe (native\dist), so there is no hub: no terminals, and computers are added'
    Say 'over ssh. To add it later, run this again with -HubBinary PATH.'
}

if (Get-Command ssh -ErrorAction SilentlyContinue) { Say 'ssh is here (for computers added over ssh)' }
elseif ($HubSrc -or (-not $NoHub -and (Test-Path $HubExe))) {
    Say 'No OpenSSH client. Add computers with a code, or install OpenSSH Client in Settings, Optional features to use ssh.'
} else { Die 'the OpenSSH client is missing. Turn it on in Settings, System, Optional features, OpenSSH Client, then run this again.' }

# ---------------------------------------------------------------- the ports
# server\ports.py says which are taken, and by which program. That program is never stopped.
function PortsPy([string[]]$a) {
    $out = @(Quietly { & $Py -B (Join-Path $Repo 'server\ports.py') @a 2>$null | ForEach-Object { "$_" } })
    $script:Rc = $LASTEXITCODE
    return $out
}
$HereBefore = Test-Path $App
$ConfigHome = Split-Path -Parent $PortsFile
if ($ReceiptTool -and -not $HereBefore -and -not (Test-Path $Old) -and
    -not (Test-Path (Join-Path $ConfigHome 'server.json')) -and -not (Test-Path (Join-Path $ConfigHome 'server.json.bak'))) {
    $SealReceipt = (Read-SetupRecord '--setup-check') -ceq 'SB_FIRST_HOME'
}
$NewKeys = -not ($HereBefore -or $Keys -or $NoKeys -or $env:SWITCHBOARD_BASE -or $env:SWITCHBOARD_CONFIG_DIR -or $env:SWITCHBOARD_NODE_CONFIG -or (Test-Path $Old))
foreach ($file in 'server.json', 'server.json.bak', 'node.json', 'device.key') {
    if (Test-Path -LiteralPath (Join-Path $ConfigHome $file)) { $NewKeys = $false }
}
# A failed first link must not turn the next wizard attempt into an ordinary update.
$PendingHome = Join-Path $Base 'first-home.pending'
$Guided = $env:SB_GUIDED_HOME -eq '1' -and -not ($env:SWITCHBOARD_BASE -or $NoLink -or $NoStart -or $NoKeys -or $NoTasks)
$env:SB_GUIDED_HOME = $null
if ($Guided -and (Test-Path -LiteralPath $PendingHome)) { $NewKeys = $true }
$RestoreLink = $Guided -and (Test-Path -LiteralPath (Join-Path $Base 'restore-home.link'))
$LinkedHere = $false
$WasPort = $Port
$WasPorts = "$Port,$DlPort,$HubPort"
$NowPorts = if ($Ports.Count) { ($Ports -join ',') -replace '[\s,]+', ',' } else { $WasPorts }
if ($Ports.Count) {
    PortsPy @('check', $NowPorts) | Out-Null
    if ($script:Rc -ne 0) { Die '-Ports takes three different ports from 1024 to 65535 (not 8136 or 8137), like 8140,8141,8142.' }
}
# (without a hub nothing opens its port)
$Skip = @(if (-not $HubSrc -and ($NoHub -or -not (Test-Path $HubExe))) { "--skip=$(($NowPorts -split ',')[-1])" })
if ($HereBefore -and $OtherPorts) {
    $got = @(PortsPy (@('pick', $NowPorts, '--ours') + $Skip))
    if ($script:Rc -ne 0) { Die 'no free port was found.' }
    $NowPorts = $got[0] -replace ' ', ','
}
# (what the Switchboard that is here listens on is its own)
if ($HereBefore) { $Skip += $WasPorts -split ',' | ForEach-Object { "--skip=$_" } }
$Taken = @(PortsPy (@('taken', $NowPorts) + $Skip) | Where-Object { $_ })
if ($script:Rc -ne 0) { Die 'the ports could not be checked.' }
if ($Taken.Count) {
    $Taken | ForEach-Object { Say ($_ -split "`t", 2)[1] }
    if (-not $OtherPorts -and -not $NoStart -and -not $NoSetup -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
        $OtherPorts = (Read-Host 'Use other ports for Switchboard? [Y/n]') -match '^\s*(y|yes)?\s*$'
    }
    if ($OtherPorts) {
        $got = @(PortsPy (@('pick', $NowPorts) + $Skip))
        if ($script:Rc -ne 0) { Die 'no free port was found.' }
        $NowPorts = $got[0] -replace ' ', ','
        Say "Using ports $($NowPorts -replace ',', ', ') instead."
    } elseif (-not $NoStart) { Die 'Nothing was installed. To use other ports, run this again with -OtherPorts.' }
}
$Port, $DlPort, $HubPort = $NowPorts -split ','
$NewPorts = $NowPorts -ne $WasPorts
# (what the environment said, for the server from before if it goes back)
$WasEnv = @{}
foreach ($n in 'SWITCHBOARD_PORT', 'SWITCHBOARD_DOWNLOADS_PORT', 'SWITCHBOARD_HUB_PORT', 'SWITCHBOARD_HUB_LISTEN') { $WasEnv[$n] = [Environment]::GetEnvironmentVariable($n) }
# (what switchboard.ps1 and the server read comes from the environment first. A server in a folder of its own keeps them in
# env.txt, and ports.json is the real one's)
if ($env:SWITCHBOARD_PORT -or ($NewPorts -and $env:SWITCHBOARD_BASE)) { $env:SWITCHBOARD_PORT = $Port }
if ($env:SWITCHBOARD_DOWNLOADS_PORT -or ($NewPorts -and $env:SWITCHBOARD_BASE)) { $env:SWITCHBOARD_DOWNLOADS_PORT = $DlPort }
if ($env:SWITCHBOARD_HUB_PORT -or ($NewPorts -and $env:SWITCHBOARD_BASE)) { $env:SWITCHBOARD_HUB_PORT = $HubPort }
$PortsBefore = if ($KeptPorts) { "$($KeptPorts.server),$($KeptPorts.downloads),$($KeptPorts.hub)" } else { '8130,8131,8132' }
PortsPy @('check', $NowPorts) | Out-Null
$MovePorts = -not $env:SWITCHBOARD_BASE -and ($NowPorts -ne $PortsBefore -or ($KeptPorts -and $KeptPorts.PSObject.Properties['moving_from'])) -and $script:Rc -eq 0

# ---------------------------------------------------------------- the server
Step 'Putting the server in place'
# First everything new, beside what is here and with the server still running: a copy that fails changes nothing.
$NewApp = Join-Path $New 'app'
$NewDl = Join-Path $New 'downloads'
$NewHub = Join-Path $New 'switchboard-hub.exe'
try {
    New-Item -ItemType Directory -Force $Base, $Logs | Out-Null
    if ($Guided -and $NewKeys) { Set-Content -LiteralPath $PendingHome -Value 'link' -Encoding unicode }
    if (Test-Path $New) { Remove-Item -Recurse -Force $New }
    New-Item -ItemType Directory -Force (Join-Path $NewApp 'agent'), (Join-Path $NewApp 'install'), (Join-Path $NewDl 'node') | Out-Null
    Copy-Item -Recurse (Join-Path $Repo 'server') (Join-Path $NewApp 'server')
    Get-ChildItem -Recurse -Directory -Filter __pycache__ (Join-Path $NewApp 'server') | Remove-Item -Recurse -Force
    Copy-Item (Join-Path $Repo 'agent\sb.py') (Join-Path $NewApp 'agent\sb.py')
    # server.py validates saved terminal colors against this catalog.
    $Schemes = 'native\crates\sb-core\src\term\schemes.json'
    if (Test-Path (Join-Path $Repo $Schemes)) {
        New-Item -ItemType Directory -Force (Split-Path (Join-Path $NewApp $Schemes)) | Out-Null
        Copy-Item (Join-Path $Repo $Schemes) (Join-Path $NewApp $Schemes)
    }
    Copy-Item (Join-Path $Here 'setup.py') (Join-Path $NewApp 'install\setup.py')
    # (which version this is, for Settings > Server and for what this script says at the end)
    if (Test-Path (Join-Path $Repo 'VERSION')) { Copy-Item (Join-Path $Repo 'VERSION') (Join-Path $NewApp 'VERSION') }
    if ($HubSrc) { Copy-Item $HubSrc $NewHub }
    Copy-Item (Join-Path $Repo 'agent\sb.py') (Join-Path $NewDl 'node\sb.py')
    # switchboard-node for each kind of computer: what a computer downloads when it joins with a code, and what links
    # this PC to its own server.
    $NodeNames = @('switchboard-node-mac', 'switchboard-node-linux', 'switchboard-node.exe')
    foreach ($f in $NodeNames) {
        foreach ($d in @($NodeDir, (Join-Path $Repo 'native\dist'))) {
            if (-not $d) { continue }
            $src = Join-Path $d $f
            if ((Test-Path $src) -and (Get-Item $src).Length -gt 0) { Copy-Item $src (Join-Path $NewDl "node\$f"); break }
        }
    }
    # Switchboard's own Python for the computers added to this server (install-agent.* downloads the one for its kind).
    $KitPys = @(Get-ChildItem (Join-Path $Repo 'python') -Filter 'python-*.tar.gz' -File -ErrorAction SilentlyContinue)
    if ($KitPys.Count) {
        New-Item -ItemType Directory -Force (Join-Path $NewDl 'python') | Out-Null
        $KitPys | ForEach-Object { Copy-Item $_.FullName (Join-Path $NewDl 'python') }
        $psums = Get-ChildItem (Join-Path $NewDl 'python') -File | ForEach-Object { "$((Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower())  $($_.Name)" }
        Set-Content -Path (Join-Path $NewDl 'python\SHA256SUMS') -Value $psums -Encoding ascii
    }
    foreach ($f in 'install-agent.sh', 'install-agent.ps1') { Copy-Item (Join-Path $Here $f) (Join-Path $NewDl $f) }
    $sums = Get-ChildItem (Join-Path $NewDl 'node') -File | ForEach-Object { "$((Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower())  $($_.Name)" }
    Set-Content -Path (Join-Path $NewDl 'node\SHA256SUMS') -Value $sums -Encoding ascii
} catch {
    $why = $_.Exception.Message
    Remove-Item -Recurse -Force $New, "$OwnPy.new" -ErrorAction SilentlyContinue
    Die "could not get the new server ready ($why). Nothing was changed."
}

# Where the hub listens, read before its small script is written again.
# The hub listens on every interface, for the computers linked to it; with keys only it keeps to this PC by itself.
# (An address an earlier install was given stays: a hub kept to one address must not come back on every one.)
$listen = $env:SWITCHBOARD_HUB_LISTEN
if (-not $listen -and "$(Get-Content -Raw (Join-Path $Base 'SwitchboardHub.vbs') -ErrorAction SilentlyContinue)" -match 'SWITCHBOARD_HUB_LISTEN=(?!0\.0\.0\.0:)([0-9a-fA-F.:\[\]]+)') { $listen = $Matches[1] }
if (-not $listen) { $listen = "0.0.0.0:$HubPort" }
elseif ($NewPorts) {  # the same address, on the new port
    $listen = $listen -replace ':\d+$', ":$HubPort"
    if ($env:SWITCHBOARD_HUB_LISTEN) { $env:SWITCHBOARD_HUB_LISTEN = $listen }
}
$ByHandNote = Join-Path $Base 'by-hand.txt'
# What starts when you sign in, and how to turn it off. Said before it's set up, and again at the end.
$PrevNoLogon = $true
if (HasTask 'SwitchboardServer') {
    $raw = (@(Quietly { schtasks /Query /TN SwitchboardServer /XML 2>$null }) -join "`n").Trim()
    $xmlAt = $raw.IndexOf('<')
    if ($xmlAt -ge 0) {
        try {
            [xml]$previous = $raw.Substring($xmlAt)
            $trig = @($previous.Task.Triggers.LogonTrigger)[0]
            if ($trig) { $PrevNoLogon = ($trig.Enabled -ieq 'false') }
        } catch { }
    }
}
if (-not ($NoTasks -or $Logon -or $NoLogon)) {
    $NoLogon = $PrevNoLogon
}
$LoginWords = if ($NoLogon) { @('Sign-in startup stays off.', "After a restart, run: powershell -NoProfile -ExecutionPolicy Bypass -File `"$Ctl`" start") } elseif ($NoTasks) { @("The server doesn't start by itself. After a restart, run: powershell -NoProfile -ExecutionPolicy Bypass -File `"$Ctl`" start") } else {
    @('The server starts when you sign in, because your other computers and phones need it.', 'To turn that off, open Settings > Server in Switchboard.') }
# A small script that runs one part with no window. As UTF-16, which Windows Script Host reads whatever the PC's own
# code page is: the paths in it have the user's name in them. (What Python prints goes to the log as UTF-8.)
function Launcher([string]$name, [string]$run) {
    $inner = "cmd /c cd /d ""$App"" && set ""SWITCHBOARD_TZ=$Iana"" && set ""PYTHONIOENCODING=utf-8"" && $run"
    Set-Content -Path (Join-Path $Base "$name.vbs") -Encoding unicode -Value ("CreateObject(""WScript.Shell"").Run """ + ($inner -replace '"', '""') + """, 0, False")
}
function Task([string]$name, [string]$cmdline, [string]$log, [string]$set = '') {
    SetAside "$name.vbs"
    # (server\logfile.py writes the log and keeps its size down)
    Launcher $name "set ""SWITCHBOARD_LOG=$log"" && $set$cmdline 2>&1 | ""$pyw"" ""$App\server\logfile.py"" ""$log"""
    if ($NoTasks) { $TaskStamps[$name] = 'none'; return }
    # Rollback restores the scripts, but the trigger lives in Task Scheduler.
    $existed = $HadOld -and (HasTask $name)
    $changedLogin = $existed -and -not $ByHandHere -and ([bool]$NoLogon -ne $PrevNoLogon)
    $added = $false
    if ($HadOld -and -not $existed) {
        # A failed lookup alone doesn't prove there was no task before this install.
        try {
            $list = @(Quietly { schtasks /Query /FO CSV /NH 2>$null })
            $added = $LASTEXITCODE -eq 0 -and -not ($list -match [regex]::Escape('"\' + $name + '"'))
        } catch { }
    }
    LogonTask $name
    if ($changedLogin) { $script:RestoreLogin += $name }
    if ($added) { $script:AddedTasks += $name }
    if ($SealReceipt) {
        try {
            $scheduler = New-Object -ComObject Schedule.Service
            $scheduler.Connect()
            $xml = [string]$scheduler.GetFolder('\').GetTask($name).Xml
            if (-not $xml) { throw 'Missing task' }
            $sha = [Security.Cryptography.SHA256]::Create()
            try { $TaskStamps[$name] = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($xml))) }
            finally { $sha.Dispose() }
        } catch { $script:SealReceipt = $false }
    }
}
# The logon task that runs a part's script. It is made from a file, as switchboard-node makes its own: Windows PowerShell
# and schtasks both change the quotes in a command line, which broke a folder with a space or an apostrophe in it. The file
# also says whose sign-in starts it. Without that it is anybody's, which only an administrator may set.
function LogonTask([string]$name) {
    $me = try { [Security.Principal.WindowsIdentity]::GetCurrent().User.Value } catch { "$env:USERDOMAIN\$env:USERNAME" }
    $me = [Security.SecurityElement]::Escape($me)
    $vbs = [Security.SecurityElement]::Escape((Join-Path $Base "$name.vbs"))
    $file = Join-Path $Base "$name.xml"
    Set-Content -LiteralPath $file -Encoding unicode -Value @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Switchboard: starts the server on this PC</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>$((-not $NoLogon).ToString().ToLowerInvariant())</Enabled><UserId>$me</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>$me</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Enabled>true</Enabled>
    <AllowStartOnDemand>true</AllowStartOnDemand></Settings>
  <Actions Context="Author"><Exec><Command>wscript.exe</Command><Arguments>"$vbs"</Arguments></Exec></Actions>
</Task>
"@
    schtasks /Create /F /TN $name /XML $file | Out-Null
    $made = $LASTEXITCODE -eq 0
    Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
    if (-not $made) { throw "could not create the logon task $name. If it was made as administrator before, run this once in PowerShell opened with `"Run as administrator`"" }
}

# With -NoTasks the tasks an earlier install made here would still start the server at sign-in. (They have the same
# names for every folder: a second server, in its own SWITCHBOARD_BASE and run by hand, leaves the real one's alone.)
$TasksOff = $NoTasks -and (-not $env:SWITCHBOARD_BASE -or ((Test-Path (Join-Path $Base 'SwitchboardServer.vbs')) -and -not (Test-Path $ByHandNote)))
$Gone = @()
$RestoreLogin = @()
$AddedTasks = @()

$HadOld = Test-Path $App
$HubLeaves = $NoHub -and (Test-Path $HubExe)
$WasUp = $HadOld -and ($Again -or (Answers 1 $WasPort))  # ($Again: it may not answer yet)
$Done = $false
$Why = 'stopped before it finished'
try {
    # (left by an update that did finish, and could not be deleted then)
    if (Test-Path -LiteralPath $Old) { Remove-Item -LiteralPath $Old -Recurse -Force }
    New-Item -ItemType Directory -Force $Old | Out-Null
    # From here to the end, what fails goes to the finally below. Nothing in here may end the script itself.
    if ($HadOld) {
        # A partial list would make PutBack remove parts that were here all along.
        $had = @($Items | Where-Object { Test-Path -LiteralPath (Join-Path $Base $_) }) + @(if ($WasUp) { '*running' })
        if ($MovePorts) { $had += "*ports=$PortsBefore|$PortsFile" }
        try {
            Set-Content -LiteralPath "$HadList.new" -Encoding unicode -Value $had
            [IO.File]::Move("$HadList.new", $HadList)
        } finally { Remove-Item -LiteralPath "$HadList.new" -Force -ErrorAction SilentlyContinue }
    }
    StopServer
    # (ports in the environment that the file can't keep stay there alone)
    if ($MovePorts) {
        PortsPy @('save', $NowPorts) | Out-Null
        if ($script:Rc -ne 0) { throw 'the ports could not be written to ports.json' }
    }
    SetAside 'app'
    MoveTo $NewApp $App
    if ($HubSrc -or $NoHub) { SetAside 'switchboard-hub.exe'; SetAside 'SwitchboardHub.vbs' }
    if ($HubSrc) { MoveTo $NewHub $HubExe }
    $HasHub = Test-Path $HubExe
    SetAside 'downloads'
    MoveTo $NewDl $Dl
    if ($NewPy) {
        $moved = $true
        try { SetAside 'python' } catch {
            if (-not (PyRuns (Join-Path $OwnPy 'python.exe'))) { throw }
            $moved = $false
            Remove-Item -Recurse -Force "$OwnPy.new" -ErrorAction SilentlyContinue
            Say "(Switchboard's own Python is in use, so the one that is here stays until the next update.)"
        }
        if ($moved) { MoveTo "$OwnPy.new" $OwnPy }
        $Py = Join-Path $OwnPy 'python.exe'
    }
    SetAside 'switchboard.ps1'
    Copy-Item (Join-Path $Here 'switchboard.ps1') $Ctl
    SetAside 'python.txt'
    Set-Content -Path (Join-Path $Base 'python.txt') -Value $Py -Encoding unicode
    Say "Server in $App"
    if ($HubSrc) { Say "Hub in $HubExe" }

    Step 'Downloads for adding machines'
    Say 'ready: sb.py and the install scripts'
    foreach ($f in $NodeNames) {
        if (Test-Path (Join-Path $Dl "node\$f")) { Say "ready: $f" }
        elseif ($HasHub) { Say "missing: $f (Add a computer can't link that kind of computer with a code yet; see docs/install.md)" }
    }

    # ------------------------------------------------------------ logon tasks
    Step 'Running it'
    Say "Server folder: $Base"
    if (-not $Standby) { $LoginWords | ForEach-Object { Say $_ } }
    $pyw = $Py  # python.exe, run hidden by wscript, so its output can go to a log
    # Each part gets a small script that runs it with no window, and a logon task that runs the script. With -NoTasks
    # only the script: switchboard.ps1 runs it (by-hand.txt tells it so), with the SWITCHBOARD_ settings this ran with
    # (env.txt).
    SetAside 'by-hand.txt'
    if ($NoTasks) {
        Set-Content -Path $ByHandNote -Encoding ascii -Value 'install-server.ps1 -NoTasks: switchboard.ps1 starts and stops every part itself.'
        $kept = Get-ChildItem Env: | Where-Object { $_.Name -like 'SWITCHBOARD_*' -and $_.Name -ne 'SWITCHBOARD_BASE' } | ForEach-Object { "$($_.Name)=$($_.Value)" }
        SetAside 'env.txt'
        Set-Content -Path $EnvFile -Encoding unicode -Value @($kept)
    }
    Task 'SwitchboardServer' """$pyw"" -u ""$App\server\server.py""" (Join-Path $Logs 'server.log')
    if ($HasHub) {
        Task 'SwitchboardHub' """$HubExe""" (Join-Path $Logs 'hub.log') "set ""SWITCHBOARD_HUB_LISTEN=$listen"" && "
    }
    Task 'SwitchboardDownloads' """$pyw"" ""$App\server\downloads.py"" --port $DlPort --directory ""$Dl""" (Join-Path $Logs 'downloads.log')
    # (switchboard.ps1 link made this one: made again, since an older one may have the wrong letters in its paths)
    if (Test-Path (Join-Path $Base 'SwitchboardNode.vbs')) {
        SetAside 'SwitchboardNode.vbs'
        Launcher 'SwitchboardNode' """$(Join-Path $Base 'switchboard-node.exe')"" run >> ""$(Join-Path $Logs 'node.log')"" 2>&1"
    }
    if (-not $NoStart) {
        Ctl-Out @('restart') | Out-Null
        $ok = Answers $Wait
        Ctl-Out @('status') | ForEach-Object { Say $_ }
        if (-not $ok) { throw $(if ($HadOld) { 'the new server did not start' } else { "the server did not start. See: powershell -File `"$Ctl`" logs" }) }
    }
    # (last, so that a run that failed earlier has not touched them)
    if ($TasksOff) {
        foreach ($t in $Tasks) {
            if (-not (HasTask $t)) {
                # (a missing task and one that could not be read end the same way: the whole list tells them apart)
                try { Quietly { schtasks /Query /FO CSV /NH 2>$null | Out-Null }; $told = $LASTEXITCODE -eq 0 } catch { $told = $false }
                if (-not $told) { Say "Windows did not say whether the logon task $t is still there. If it is, it starts Switchboard when you sign in: look in Task Scheduler." }
                continue
            }
            try { Quietly { schtasks /Delete /TN $t /F 2>$null | Out-Null } } catch { }
            if (HasTask $t) { throw "could not remove the logon task $t, which starts Switchboard when you sign in" }
            $Gone += $t
        }
        if ($Gone.Count) { Say 'Switchboard no longer starts when you sign in.' }
    }
    # Retire the recovery list before deleting any part of the previous install.
    if ($HadOld) { Remove-Item -LiteralPath $HadList -Force -ErrorAction Stop }
    $Done = $true
} catch { $Why = $_.Exception.Message } finally {
    # (in finally, so that Ctrl+C puts the old server back too)
    if (-not $Done) {
        Remove-Item -Recurse -Force $New, "$OwnPy.new" -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $HadList) {
            if ($NewPorts) { $OurPorts = @($OurPorts) + $Port }  # (the new one may have announced itself already)
            StopServer
            $PortsBack = $true
            $Port = $WasPort
            foreach ($n in $WasEnv.Keys) {
                if ($WasEnv[$n]) { Set-Item -Path "Env:$n" -Value $WasEnv[$n] } else { Remove-Item -Path "Env:$n" -ErrorAction SilentlyContinue }
            }
            Start-Sleep 1
            $back = PutBack
            foreach ($t in $AddedTasks) {
                try {
                    Quietly { schtasks /Delete /TN $t /F 2>$null | Out-Null }
                    if ($LASTEXITCODE -ne 0) { throw 'Delete failed' }
                } catch { $Why += ". Check Task Scheduler. Could not remove the new task $t." }
            }
            $NoLogon = $PrevNoLogon
            foreach ($t in ($Gone + $RestoreLogin)) { try { LogonTask $t } catch { $Why += ". Also, $($_.Exception.Message)" } }
            if ($back -and ($WasUp -or -not $NoStart)) { Ctl-Out @('start') | Out-Null; $up = Answers $Wait } else { $up = $false }
            $v = VersionOf $App
            $name = if ($v) { "Switchboard $v" } else { 'It' }
            if (-not $PortsBack) { $Why += ". Check ports.json. Run the installer again with -Ports $PortsBefore to restore the previous addresses." }
            elseif (-not $back) { $Why += ". $StillOld" }
            elseif ($up) { $Why += ". The server that was here before was put back. $name is running now." }
            elseif ($WasUp -or -not $NoStart) { $Why += ". The server that was here before was put back, but it does not answer. See: powershell -File `"$Ctl`" logs" }
            else { $Why += '. The server that was here before was put back.' }
        }
    }
}
if (-not $Done) { Die $Why }
# (only now: an update that fails puts the old hub back, and that one needs its logon task)
if (-not $HasHub -and -not $NoTasks) {
    try { Quietly { schtasks /Delete /TN 'SwitchboardHub' /F 2>$null | Out-Null } } catch { }
    if (HasTask 'SwitchboardHub') { Say 'The logon task SwitchboardHub could not be removed, and it has nothing to start any more. Remove it in Task Scheduler.' }
}
if ($HubLeaves) { Say 'The hub that was here is stopped and removed (-NoHub). Computers that were linked with a code can be added again over ssh.' }
Remove-Item -Recurse -Force $Old, $Bad, $New, (Join-Path $Base 'app.old'), "$HubExe.old", "$OwnPy.old" -ErrorAction SilentlyContinue

# What to change by hand after a server that was here got other ports.
function Ports-Changed {
    Say 'The ports changed.'
    if ($Port -ne ($WasPorts -split ',')[0]) {
        Say "If you entered an address in the app, open Settings, Server. Keep the same home address and change the port to $Port."
    }
    if ($HasHub -and $HubPort -ne ($WasPorts -split ',')[2]) {
        Say "For computers linked by address, open Add a computer and use a new code and command for hub port $HubPort."
    }
}
if ($NoStart) {
    if ($Standby) {
        Say 'Installed as a standby: nothing runs. This computer can take over as the home computer.'
        Say 'On the home computer, run: switchboard-node home move <this computer>'; exit 0
    }
    if ($NewPorts -and $HereBefore) { Ports-Changed }
    Say "Installed. Start it with: powershell -NoProfile -ExecutionPolicy Bypass -File `"$Ctl`" start"; exit 0
}
$v = VersionOf $App
if ($v) { Say "Switchboard $v is running now." }
if ($NewPorts) {
    Say "Ports $Port, $DlPort and $HubPort, for the server, the downloads and the hub"
    if ($HereBefore) {
        Ports-Changed
        # (an update leaves the switchboard-node that is here as it is, and the status above says when it is too old for this)
        $KeysPy = Join-Path $App 'server\keys.py'
        $on = (Quietly { & $Py $KeysPy mode 2>$null } | Select-Object -First 1) -in 'both', 'only'
        if ($on -and -not (Quietly { & $Py $KeysPy old 2>$null })) { Say 'Devices paired with a key go on as they are.' }
    }
}

# ---------------------------------------------------------------- this PC, linked to its own server
if ($HasHub -and -not $NoLink) {
    Step 'Linking this PC'
    $linkArgs = @('link', '--first')
    if ($RestoreLink -or ($Guided -and $NewKeys)) { $linkArgs += '--resume-home' }
    $said = @(Ctl-Out $linkArgs)
    if (($RestoreLink -or ($Guided -and $NewKeys)) -and $script:Rc -ne 0) {
        Die 'The server started but this PC could not connect. Check that Windows allowed the link program, then retry setup.'
    }
    if ($RestoreLink) { Remove-Item -LiteralPath (Join-Path $Base 'restore-home.link') -ErrorAction SilentlyContinue }
    if ($script:Rc -eq 0) { $LinkedHere = $true; Say 'This computer is linked to its own server, so its chats show on the board.' }
    elseif ($script:Rc -eq 3) { Say "This server has other computers already, so this one was not linked. To link it too, run: powershell -File `"$Ctl`" link" }
    else {
        Say 'This computer could not be linked to its own server:'
        $said | ForEach-Object { Say "  $_" }
        Say "The server is installed and running. To link this computer, run: powershell -File `"$Ctl`" link"
    }
}

# ---------------------------------------------------------------- keys (-Keys)
# Turns keys on (switchboard.ps1 keys on: the mode in server.json, a restart, and a wait for the node here), then
# takes a code and a link for the next computer from the node. It never fails the install: the server runs either
# way, and what did not work is said with the line to run.
$OfferAfterSetup = $false
if ($Keys -or ($NewKeys -and $LinkedHere -and (Test-Path (Join-Path $App 'server\keys.py')))) {
    Step 'Keys'
    $script:Rc = 0
    $only = (& $Py (Join-Path $App 'server\keys.py') mode | Select-Object -First 1) -eq 'only'
    # ('keys on' would open the ports again, which -Keys on an update was not asked to do)
    if (-not $only) { $said = @(Ctl-Out @('keys', 'on')) }
    if ($script:Rc -ne 0) {
        if ($Guided -and $NewKeys) { Die 'This PC linked, but device keys are not ready. Retry setup before pairing a phone.' }
        Say 'Keys could not be turned on:'
        $said | ForEach-Object { Say "  $_" }
        Say "The server is installed and running. To turn keys on, run: powershell -File `"$Ctl`" keys on"
    } else {
        if ($only) {
            Say 'Keys only is on here and stays on. -Keys would have opened the ports to the network again.'
            Say "To open them, run: powershell -File `"$Ctl`" keys on"
        } else { Say 'Keys are on: use a pairing link, or a short code if a relay is set.' }
        if ($Guided -and $NewKeys) { Remove-Item -LiteralPath $PendingHome -ErrorAction SilentlyContinue }
        $OfferAfterSetup = [bool]$Keys
    }
}
# ---------------------------------------------------------------- optional settings (-Set)
if ($SetText) {
    Step 'Optional settings'
    & $Py (Join-Path $App 'install\setup.py') --server "http://127.0.0.1:$Port" --set $SetText
    if ($LASTEXITCODE -ne 0) { Say "None of the optional settings changed. To see their names, run: powershell -File `"$Ctl`" setup --options" }
}
Say ''
Say 'Other devices reach the server only if Windows Firewall lets them. In PowerShell opened with "Run as administrator":'
$fw = if ($HasHub) { "$Port,$DlPort,$HubPort" } else { "$Port,$DlPort" }
Say "  New-NetFirewallRule -DisplayName Switchboard -Direction Inbound -Protocol TCP -LocalPort $fw -Action Allow -Profile Private"
if ($Keys) { Say 'Computers that joined with a key need no rule: they connect to this PC with their key.' }

if ($SealReceipt) {
    $record = Read-SetupRecord '--setup-receipt'
    if ($record -cmatch '^SB_RECEIPT [^\r\n]+$') { Write-Output $record }
    else { Say 'Setup could not save an undo record.' }
}
} finally {
    if ($InstallLock) { $InstallLock.Dispose() }
}

# ---------------------------------------------------------------- first-run setup
if (-not $NoSetup -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
    Step 'First-run setup'
    & $Py (Join-Path $App 'install\setup.py') --server "http://127.0.0.1:$Port"
} else {
    Say ''
    Say "Next: run  powershell -File `"$Ctl`" setup  to pick the server's address, add your computers and choose the optional settings."
    # say once which optional settings this version brought (all off), when someone is there to read it
    if ([Environment]::UserInteractive -and -not [Console]::IsOutputRedirected) { & $Py (Join-Path $App 'install\setup.py') --server "http://127.0.0.1:$Port" --new-options }
}
if ($OfferAfterSetup) {
    $code = @(Ctl-Out @('code'))
    if ($script:Rc -ne 0) {
        Say 'A code for the next computer could not be made:'
        $code | ForEach-Object { Say "  $_" }
        Say "To get one, run: powershell -File `"$Ctl`" code"
    } else {
        Say "For the next computer (this works once, for a few minutes; 'switchboard.ps1 code' gives another):"
        $code | ForEach-Object { Say "  $_" }
        Say 'Mac or Linux: use install-agent.sh --pair CODE --node PATH'
        Say 'Windows: use install-agent.ps1 -Pair CODE -Node PATH'
        Say 'Use the helper installer from the unpacked server kit. Replace CODE with the code or quoted link and PATH with the switchboard-node file for that computer in native/dist.'
    }
}
Say ''
$LoginWords | ForEach-Object { Say $_ }
