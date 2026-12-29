# switchboard.ps1: start, stop and check the Switchboard server on this Windows PC, and link this PC to it.
# install-server.ps1 puts it in %LOCALAPPDATA%\Switchboard.
# Usage: switchboard.ps1 start|stop|restart|status|logs|setup|link|keys on|only|off|status|code|pair <code-or-link>|
#        devices|forget <name>|uninstall [--purge] [--yes]
# link links this PC to the server it runs, so its own chats show on the board. keys says how the other computers
# reach this one (server\keys.py); code, pair, devices and forget are switchboard-node's own, passed on.
# uninstall removes Switchboard from this PC: the helper's changes to Claude Code, switchboard-node, the server and
# its logon tasks, Switchboard's own Python, and the app when its uninstaller is here. Settings, history and keys
# stay unless --purge is given. It says what it removed and what it left.
param([string]$Verb = 'status', [Parameter(ValueFromRemainingArguments = $true)] $Rest)
$ErrorActionPreference = 'Stop'

# (SWITCHBOARD_BASE and the ports below are for this script's own tests, and for a server run on other ports beside
# the real one)
$RealBase = Join-Path $env:LOCALAPPDATA 'Switchboard'
# Resolve symlinks and junctions so comparing folders compares the folders themselves, not their names (#519).
function Real-Folder([string]$p) {
    if (-not $p) { return '' }
    $full = try { [System.IO.Path]::GetFullPath($p).TrimEnd('\', '/') } catch { return $p.TrimEnd('\', '/') }
    $root = [System.IO.Path]::GetPathRoot($full)
    $rest = $full.Substring($root.Length)
    $cur = $root.TrimEnd('\', '/')
    if ($root -match '^[A-Za-z]:\\?$') { $cur = $root.Substring(0, 2) + '\' } elseif (-not $cur) { $cur = '/' }
    foreach ($part in ($rest -split '[\\/]' | Where-Object { $_ })) {
        $cur = Join-Path $cur $part
        for ($i = 0; $i -lt 8; $i++) {
            $item = Get-Item -LiteralPath $cur -Force -ErrorAction SilentlyContinue
            if (-not $item) { break }
            $tgt = if ($item.PSObject.Properties['LinkTarget'] -and $item.LinkTarget) { $item.LinkTarget }
                   elseif ($item.PSObject.Properties['Target'] -and $item.Target) { @($item.Target)[0] }
                   else { $null }
            if (-not $tgt) { break }
            $tgt = ($tgt -replace '^\\\?\?\\', '').TrimEnd('\', '/')
            $next = if ([System.IO.Path]::IsPathRooted($tgt)) { $tgt } else { Join-Path (Split-Path $cur -Parent) $tgt }
            $next = try { [System.IO.Path]::GetFullPath($next).TrimEnd('\', '/') } catch { $next.TrimEnd('\', '/') }
            if ($next -eq $cur) { break }
            $cur = $next
        }
    }
    return $cur.TrimEnd('\', '/')
}
function Same-Folder([string]$a, [string]$b) {
    if (-not $a -or -not $b) { return $false }
    return [string]::Equals((Real-Folder $a), (Real-Folder $b), [StringComparison]::OrdinalIgnoreCase)
}
# (a server in a folder of its own has this script in it, which is for that one)
$InBase = @('by-hand.txt', 'python.txt', 'app\server\server.py', 'uninstall\leftovers.py' | Where-Object { Test-Path (Join-Path $PSScriptRoot $_) }).Count -gt 0
$Base = if ($env:SWITCHBOARD_BASE) { $env:SWITCHBOARD_BASE } elseif ($InBase) { $PSScriptRoot } else { $RealBase }
$IsRealBase = Same-Folder $Base $RealBase
# install-server.ps1 -NoTasks leaves this file: nothing starts when you sign in, and this command starts and stops
# every part itself, the node too.
$ByHand = Test-Path (Join-Path $Base 'by-hand.txt')
# What such a server runs with: NAME=VALUE lines, one SWITCHBOARD_ setting each, set before anything is started or
# asked. A setting that is already in the environment wins.
$EnvFile = Join-Path $Base 'env.txt'
if ($ByHand -and (Test-Path $EnvFile)) {
    foreach ($l in Get-Content $EnvFile) {
        if ($l -match '^\s*(SWITCHBOARD_[A-Z0-9_]+)=(.*)$' -and -not (Test-Path "Env:$($Matches[1])")) { Set-Item -Path "Env:$($Matches[1])" -Value $Matches[2].Trim() }
    }
}
$App = Join-Path $Base 'app'
$Logs = Join-Path $Base 'logs'
$Dl = Join-Path $Base 'downloads'
$Tasks = @('SwitchboardServer', 'SwitchboardHub', 'SwitchboardDownloads')
$Py = (Get-Content (Join-Path $Base 'python.txt') -ErrorAction SilentlyContinue | Select-Object -First 1)
# This person's folder, as the server finds it (USERPROFILE) and as switchboard-node and the hub do: a HOME that an
# ssh session, Git Bash or a test sets moves nothing. The link is looked for where the node keeps it, so a PC that
# is linked is never linked a second time.
$Me = if ($env:USERPROFILE) { $env:USERPROFILE } else { $HOME }
$NodeHome = $Me
$Cfg = Join-Path $Me '.config\switchboard'
# The ports: from the environment, else from ports.json (server\ports.py writes it when another program had one of the
# usual ones), else the usual ones. A server in a folder of its own has them in env.txt.
$PortsFile = Join-Path $(if ($env:SWITCHBOARD_CONFIG_DIR) { $env:SWITCHBOARD_CONFIG_DIR } else { Join-Path $Me '.config\switchboard' }) 'ports.json'
$KeptPorts = if ($IsRealBase) { try { Get-Content -Raw -LiteralPath $PortsFile -ErrorAction Stop | ConvertFrom-Json } catch { $null } }
function PortOf([string]$set, [string]$name, [string]$usual) {
    if ($set) { return $set }
    if ($KeptPorts -and "$($KeptPorts.$name)" -match '^\d+$') { return "$($KeptPorts.$name)" }
    return $usual
}
$Port = PortOf $env:SWITCHBOARD_PORT 'server' '8130'
$DlPort = PortOf $env:SWITCHBOARD_DOWNLOADS_PORT 'downloads' '8131'
$HubPort = PortOf $env:SWITCHBOARD_HUB_PORT 'hub' '8132'
$HubUrl = if ($env:SWITCHBOARD_HUB_URL) { $env:SWITCHBOARD_HUB_URL } else { "http://127.0.0.1:$HubPort" }
$HubWait = if ($env:SWITCHBOARD_HUB_WAIT) { [int]$env:SWITCHBOARD_HUB_WAIT } else { 10 }
$NodeCfg = if ($env:SWITCHBOARD_NODE_CONFIG) { $env:SWITCHBOARD_NODE_CONFIG } else { Join-Path $NodeHome '.config\switchboard\node.json' }
$HubExe = Join-Path $Base 'switchboard-hub.exe'

# The processes, found by what they run (the logon tasks only start them, through a hidden script).
# The downloads were `python -m http.server 8131` before they were server\downloads.py: one started that way by an
# older install is still found, so an update stops it.
# The hub is found by where its program is. The node is this command's to stop only when it also started it
# (-NoTasks): one that switchboard-node installed runs from its own logon task and reads the mode by itself.
$NodeExe = Join-Path $Base 'switchboard-node.exe'
$KeysPy = Join-Path $App 'server\keys.py'
function Old-Downloads([string]$line) {
    return $IsRealBase -and $line -like '*http.server 8131*' -and
        $line -match ('(?:^|\s)-m\s+http\.server\s+8131\s+--directory\s+"?' + [regex]::Escape($Dl) + '"?(?=\s|$)')
}
function Procs {
    Get-CimInstance Win32_Process -Filter "Name = 'python.exe' OR Name = 'pythonw.exe'" |
        Where-Object { $_.CommandLine -and ($_.CommandLine -like "*$App\server\server.py*" -or $_.CommandLine -like "*$App\server\downloads.py*" -or (Old-Downloads $_.CommandLine)) }
    $exes = @($HubExe); if ($ByHand) { $exes += $NodeExe }
    Get-CimInstance Win32_Process -Filter "Name = 'switchboard-hub.exe' OR Name = 'switchboard-node.exe'" |
        Where-Object { $_.ExecutablePath -and ($exes -contains $_.ExecutablePath) }
}

function Up([string]$url) {
    try { Invoke-WebRequest -UseBasicParsing -Uri $url -TimeoutSec 3 | Out-Null; 'running' } catch { 'not answering' }
}

function Part-Running([string]$task, $procs) {
    switch ($task) {
        'SwitchboardServer'    { return @($procs | Where-Object { $_.CommandLine -like "*$App\server\server.py*" }).Count -gt 0 }
        'SwitchboardDownloads' { return @($procs | Where-Object { $_.CommandLine -like "*$App\server\downloads.py*" -or (Old-Downloads $_.CommandLine) }).Count -gt 0 }
        'SwitchboardHub'       { return @($procs | Where-Object { $_.ExecutablePath -eq $HubExe }).Count -gt 0 }
        'SwitchboardNode'      { return @($procs | Where-Object { $_.ExecutablePath -eq $NodeExe }).Count -gt 0 }
        default { return $false }
    }
}

# Each part has a small script that runs it with no window (install-server.ps1 writes them). The logon tasks run
# those; without tasks (-NoTasks) this command runs them itself. Never starts a part that already runs.
function Start-Parts {
    $running = @(Procs)
    if (-not $ByHand) {
        foreach ($t in $Tasks) {
            if ((Test-Path (Join-Path $Base "$t.vbs")) -and -not (Part-Running $t $running)) { schtasks /Run /TN $t | Out-Null }
        }
        return
    }
    foreach ($t in ($Tasks + 'SwitchboardNode')) {
        $vbs = Join-Path $Base "$t.vbs"
        if ((Test-Path $vbs) -and -not (Part-Running $t $running)) { Start-Process -FilePath 'wscript.exe' -ArgumentList "`"$vbs`"" | Out-Null }
    }
}
# Apple's dns-sd, when this PC has it, announces the server on the network (server\bonjour.py starts it). It outlives a
# server that is ended, and keeps app in use. Only the one for this server's port, by its exact command, and
# none when nothing says which port a server in its own folder has.
function Announcer {
    $announcePort = $Port
    if ($ByHand -and (Test-Path -LiteralPath $EnvFile)) {
        $noted = Get-Content -LiteralPath $EnvFile | ForEach-Object { if ($_ -match '^\s*SWITCHBOARD_PORT=(\d+)\s*$') { $Matches[1] } } | Select-Object -First 1
        if ($noted) { $announcePort = $noted }
    }
    if (-not $env:SWITCHBOARD_PORT -and (-not $IsRealBase -or ($ByHand -and -not (Test-Path $EnvFile)))) { return }
    Get-CimInstance Win32_Process -Filter "Name = 'dns-sd.exe'" | Where-Object { $_.CommandLine -like "* _switchboard._tcp local $announcePort url=*" }
}
function Stop-Parts { @(Procs) + @(Announcer) | Where-Object { $_ } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }

# Runs a program and returns what it printed, a line each; $script:Rc is how it ended. What it prints as an error
# is kept with the rest (and is not an error of this script).
function Run-Out([string]$exe, [string[]]$a) {
    $old = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    try { $out = @(& $exe @a 2>&1 | ForEach-Object { "$_" }); $script:Rc = $LASTEXITCODE } catch { $out = @("$_"); $script:Rc = 1 }
    $ErrorActionPreference = $old
    return $out
}

# Runs a block with programs in it. Windows PowerShell 5 takes what a program prints as an error, and `2>` catches, for an
# error of this script, and stops at it; not in here.
function Quietly([scriptblock]$do) { $ErrorActionPreference = 'Continue'; & $do }

# off, both or only; off where this server knows nothing of keys
function Keys-Mode {
    if (-not $Py -or -not (Test-Path $KeysPy)) { return 'off' }
    try { $m = (Quietly { & $Py $KeysPy mode 2>$null } | Select-Object -First 1) } catch { $m = '' }
    if ($m -in 'both', 'only') { return $m }
    return 'off'
}

function Status {
    $keys = Keys-Mode
    Write-Host 'Switchboard on this PC'
    Write-Host "  server     http://127.0.0.1:$Port  $(Up "http://127.0.0.1:$Port/api/summary")"
    if (Test-Path $HubExe) { Write-Host "  hub        http://127.0.0.1:$HubPort  $(Up "http://127.0.0.1:$HubPort/healthz")" }
    else { Write-Host '  hub        not installed (terminals and linked computers are off)' }
    if ($keys -eq 'only') { Write-Host '  downloads  not served (keys only)' }
    else { Write-Host "  downloads  http://127.0.0.1:$DlPort  $(Up "http://127.0.0.1:$DlPort/node/SHA256SUMS")" }
    if ($keys -eq 'both') { Write-Host '  keys       on: computers connect with a key or by address' }
    if ($keys -eq 'only') { Write-Host '  keys       only: computers connect with a key, and the ports are closed to the network' }
    if ($keys -ne 'off') { Quietly { & $Py $KeysPy old 2>$null } | ForEach-Object { Write-Host "  $_" } }
}

# keys on|only|off|status. The mode is one word in server.json (server\keys.py writes it, and refuses "only" while
# that would cut a computer off); the server, the hub and the downloads read it when they start, so they are started
# again. A home computer that others join with a key needs the hub beside the server and switchboard-node linked to
# it: without either, turning keys on is refused with what to run. Status and off always work.
function Keys {
    $what = if ($Rest.Count) { [string]$Rest[0] } else { 'status' }
    $more = @($Rest | Select-Object -Skip 1)
    $usage = 'usage: switchboard.ps1 keys on|only [--force]|off|status'
    if ($what -notin 'on', 'only', 'off', 'status') { Write-Host $usage; exit 2 }
    if ($more.Count -and -not ($what -eq 'only' -and $more.Count -eq 1 -and $more[0] -eq '--force')) { Write-Host $usage; exit 2 }
    if (-not $Py -or -not (Test-Path $KeysPy)) { Write-Host 'The server is not installed on this PC.'; exit 1 }
    if ($what -eq 'status') { & $Py $KeysPy status; exit $LASTEXITCODE }
    if ($what -ne 'off') {
        if (-not (Test-Path $HubExe)) {
            Write-Host 'Keys need the hub on this home computer, and it is not installed here.'
            Write-Host 'Run install-server.ps1 again from a copy of Switchboard that has switchboard-hub.exe, or with -HubBinary PATH.'
            exit 1
        }
        if (-not (Test-Path $NodeExe)) {
            Write-Host 'Keys need switchboard-node on this home computer, and it is not installed here.'
            Write-Host 'Link this computer first: switchboard.ps1 link'
            exit 1
        }
    }
    & $Py $KeysPy $what @more
    if ($LASTEXITCODE -eq 3) { exit 0 }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Stop-Parts; Start-Sleep 1; Start-Parts
    & $Py $KeysPy wait
    exit $LASTEXITCODE
}

# ---------------------------------------------------------------- link this PC to its own server
$AskPy = @'
import json, sys, urllib.request
what, where = sys.argv[1], sys.argv[2]
if what == 'fleet':  # how many computers fleet.json lists; 0 with no file, -1 when it cannot be read
    try:
        d = json.load(open(where, encoding='utf-8'))
    except FileNotFoundError:
        print(0)
        sys.exit(0)
    except Exception:
        print(-1)
        sys.exit(0)
    rows = d if isinstance(d, list) else d.get('machines') if isinstance(d, dict) else None
    print(len(rows) if isinstance(rows, list) else -1)
    sys.exit(0)
path, data = ('/internal/nodes', None) if what == 'nodes' else ('/internal/pair', b'{}')
req = urllib.request.Request(where + path, data=data, headers={'Content-Type': 'application/json'})
try:  # straight there, never through a proxy from the environment
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=5) as r:
        v = json.loads(r.read() or b'{}')
    print(len(v['nodes']) if what == 'nodes' else v['code'])
except Exception:
    sys.exit(1)
'@
# nodes: how many computers the hub has linked. code: a new code. fleet: how many computers the server lists.
# Nothing when it cannot say.
function Ask([string]$what) {
    $where = if ($what -eq 'fleet') { Join-Path $Cfg 'fleet.json' } else { $HubUrl }
    $out = @(Run-Out $Py @('-c', $AskPy, $what, $where))
    if ($script:Rc -ne 0 -or -not $out.Count) { return $null }
    return ([string]$out[0]).Trim()
}

# Writes the small script that runs one part with no window, its output in a log. As UTF-16: see install-server.ps1.
function Runner([string]$name, [string]$cmdline, [string]$log) {
    $inner = "cmd /c cd /d ""$App"" && $cmdline >> ""$log"" 2>&1"
    Set-Content -Path (Join-Path $Base "$name.vbs") -Encoding unicode -Value ("CreateObject(""WScript.Shell"").Run """ + ($inner -replace '"', '""') + """, 0, False")
}

# Links this PC to the server it runs, so its own chats show on the board: the helper for Claude Code, a code from
# the hub (which gives one only to this PC), and switchboard-node. With --first (what install-server.ps1 asks after
# a start) it does so only when the server has no computers yet. Ends 0 when it linked, 3 when there was nothing to
# do, 1 with the reason when it could not. A PC with a node.json is never linked a second time.
function Link {
    $first = ($Rest.Count -gt 0 -and [string]$Rest[0] -eq '--first')
    $node = Join-Path $Dl 'node\switchboard-node.exe'
    $sb = Join-Path $NodeHome '.claude\switchboard\sb.py'
    if (-not (Test-Path $HubExe)) {
        if ($first) { exit 3 }
        Write-Host 'This server has no hub, so computers are added over ssh. Run: switchboard.ps1 setup'; exit 1
    }
    if ((Test-Path $NodeCfg) -and (Test-Path $NodeExe)) {
        if (-not $first) { Write-Host "This computer is linked already. To link it again, first run: `"$NodeExe`" uninstall" }
        exit 3
    }
    # A link that is here with no switchboard-node beside this server belongs to a node installed somewhere else on
    # this PC (this is a server run from another folder beside the real one): pairing would replace that link.
    if ($ByHand -and (Test-Path $NodeCfg)) {
        Write-Host "This computer is linked already ($NodeCfg), by a switchboard-node that is not this server's. It is left as it is."
        exit 1
    }
    if (-not $Py) { Write-Host 'Python 3 was not found.'; exit 1 }
    if (-not (Test-Path $NodeCfg)) {
        # (the hub was started a moment ago, so it gets a few seconds to answer)
        $n = $null
        foreach ($i in 1..$HubWait) { $n = Ask 'nodes'; if ($null -ne $n) { break }; Start-Sleep 1 }
        if ($null -eq $n) { Write-Host 'The hub on this computer did not answer.'; exit 1 }
        if ($first -and -not ($n -eq '0' -and (Ask 'fleet') -eq '0')) { exit 3 }
    } elseif ($first) { exit 3 }  # linked by an earlier run whose last step failed: only `link` finishes it
    if (-not (Test-Path $node) -or (Get-Item $node).Length -eq 0) { Write-Host 'This server has no switchboard-node for this kind of computer.'; exit 1 }
    if (-not (Test-Path $sb)) {
        New-Item -ItemType Directory -Force (Split-Path $sb) | Out-Null
        Copy-Item (Join-Path $App 'agent\sb.py') $sb -Force
        $out = @(Run-Out $Py @($sb, 'install'))
        if ($script:Rc -ne 0) { Remove-Item -Force $sb -ErrorAction SilentlyContinue; Write-Host "The helper for Claude Code could not be set up: $($out -join ' ')"; exit 1 }
    }
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('sb-link-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force $tmp | Out-Null
    $new = Join-Path $tmp 'switchboard-node.exe'
    Copy-Item $node $new
    try {
        if (-not (Test-Path $NodeCfg)) {
            $code = Ask 'code'
            if (-not $code) { Write-Host 'The hub on this computer gave no code.'; exit 1 }
            $out = @(Run-Out $new @('pair', ($HubUrl -replace '^[a-zA-Z]+://', ''), $code))
            if ($script:Rc -ne 0) { $out | ForEach-Object { Write-Host $_ }; exit 1 }
        }
        if ($ByHand) {  # nothing starts when you sign in: a background process, like the server itself here
            Copy-Item $new $NodeExe -Force
            New-Item -ItemType Directory -Force $Logs | Out-Null
            Runner 'SwitchboardNode' """$NodeExe"" run" (Join-Path $Logs 'node.log')
            Start-Process -FilePath 'wscript.exe' -ArgumentList "`"$(Join-Path $Base 'SwitchboardNode.vbs')`"" | Out-Null
        } else {
            $out = @(Run-Out $new @('install'))
            if ($script:Rc -ne 0) {
                $out | ForEach-Object { Write-Host $_ }
                Write-Host 'The link is saved, but switchboard-node could not be set to run when you sign in.'; exit 1
            }
        }
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
    Write-Host 'This computer is linked to its own server.'
    exit 0
}

# code, pair, devices and forget are switchboard-node's own: this passes them on, so there is one command to know.
function Node-Cmd {
    if (-not (Test-Path $NodeExe)) {
        Write-Host 'switchboard-node is not installed on this PC. On the home computer, run: switchboard.ps1 link'
        Write-Host 'To join another home computer instead: install-agent.ps1 -Pair <code or link>'
        exit 1
    }
    & $NodeExe $Verb @Rest
    exit $LASTEXITCODE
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
# True when a logon task starts something in this server's folder. Their names are fixed, so with a second server in
# another folder the tasks are the other one's.
function Task-Here([string]$name) {
    return (Task-Runs $name).IndexOf($Base.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase) -ge 0
}
# Why a logon task may still be there, or '' when Windows lists its tasks and it is not one of them. (Asking for one
# task by name ends the same way whether it is missing or could not be read.)
function Task-Left([string]$name, [bool]$here) {
    $all = @(Run-Out 'schtasks' @('/Query', '/FO', 'CSV', '/NH'))
    if ($script:Rc -ne 0) { return "the logon task $name may still be there: Windows did not list its tasks. Look in Task Scheduler." }
    if (-not @($all | Where-Object { $_ -like "*\$name`"*" }).Count) { return '' }
    if ($here) { return "the logon task $name, which could not be removed. Remove it in Task Scheduler." }
    if (Task-Runs $name) { return "the logon task $name, which starts something else than this server." }
    return "the logon task $name, which could not be read. Look in Task Scheduler."
}

# What install-server.ps1 and this command put in a server's folder.
$BaseNames = @('app', 'app.old', 'app.new', 'downloads', 'logs', 'python', 'python.old', 'python.new', 'python.bad', 'python.txt', 'old', 'new', 'bad',
               'by-hand.txt', 'env.txt', 'update', 'uninstall', 'Switchboard*.vbs', 'switchboard.ps1', 'switchboard-hub.exe*',
               'switchboard-node.exe', 'switchboard-node.*.old', 'switchboard-node.vbs', 'switchboard-node-task.xml')

# A server run from a folder of its own beside the real one: only that folder's own things go. Everything else on
# this PC (the logon tasks, the helper, the computer link, the app, settings and keys) belongs to the real one.
function Uninstall-Beside {
    if (-not (Test-Path (Join-Path $App 'server\server.py')) -and -not (Test-Path (Join-Path $Base 'python.txt')) -and -not $ByHand) {
        Write-Host "There is no Switchboard server in $Base. Nothing was removed."; exit 1
    }
    Stop-Parts
    $ours = @($Tasks | Where-Object { Task-Here $_ })
    foreach ($t in $ours) { Run-Out 'schtasks' @('/Delete', '/TN', $t, '/F') | Out-Null }
    Start-Sleep 1
    Remove-Names $BaseNames
    Write-Host "Removed the Switchboard server in $Base."
    foreach ($t in $ours) { $l = Task-Left $t $true; if ($l) { Write-Host "Left: $l" } }
    $rest = @(Get-ChildItem -Force $Base -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    if ($rest.Count) { Write-Host "Left in that folder: $($rest -join ', ')" }
    else { Remove-Item -Force $Base -ErrorAction SilentlyContinue }
    Write-Host 'Left as they were, because this PC''s other Switchboard uses them: any logon tasks of its own, the helper in Claude'
    Write-Host "Code, switchboard-node, the app, and the settings, history and keys in $Cfg and $Me\.local\share\switchboard."
    Write-Host "To remove that one, run: powershell -ExecutionPolicy Bypass -File `"$RealBase\switchboard.ps1`" uninstall"
}
function Remove-Names([string[]]$names) {
    Get-ChildItem -Force $Base -ErrorAction SilentlyContinue | Where-Object { $n = $_.Name; $names | Where-Object { $n -like $_ } } |
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
}

function Uninstall {
    $purge = @($Rest | Where-Object { $_ -in '--purge', '-Purge', '-purge' }).Count -gt 0
    $yes = @($Rest | Where-Object { $_ -in '--yes', '-y', '-Yes', '-yes' }).Count -gt 0
    $odd = @($Rest | Where-Object { $_ -notin '--purge', '-Purge', '-purge', '--yes', '-y', '-Yes', '-yes' })
    if ($odd.Count) { Write-Host 'usage: switchboard.ps1 uninstall [--purge] [--yes]'; exit 2 }
    if (-not $env:SWITCHBOARD_BASE -and -not $InBase -and -not (Same-Folder $PSScriptRoot $RealBase)) {
        Write-Host "This copy of switchboard.ps1 is not in a server's folder, so it can't tell which server to remove. Nothing was removed."
        Write-Host "Set SWITCHBOARD_BASE to the server's folder and run it again. The usual one is $RealBase"
        exit 1
    }
    # Beside another server, when no logon task starts this one or when the usual folder has a server too: settings,
    # keys and the helper are for the whole PC, so they stay.
    $beside = (-not $IsRealBase) -and
        ((Test-Path (Join-Path $RealBase 'app\server\server.py')) -or -not @($Tasks | Where-Object { Task-Here $_ }).Count)
    # The list of what is outside this folder (server\leftovers.py, the one the installer uses too), where a run
    # that was stopped halfway finds it again.
    $Tool = @((Join-Path $App 'server\leftovers.py'), (Join-Path $Base 'uninstall\leftovers.py')) | Where-Object { Test-Path $_ } | Select-Object -First 1
    $keys = $yes
    if (-not $yes -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
        $q = if ($beside) { "Remove only the Switchboard server in ${Base}? [y/N]" } elseif ($purge) { 'Remove Switchboard from this PC, with its settings, history and keys? [y/N]' } else { 'Remove Switchboard from this PC? Settings and history are kept. [y/N]' }
        if ((Read-Host $q) -notmatch '^(y|yes)$') { Write-Host 'Nothing was removed.'; exit 1 }
        if ($purge -and -not $beside -and $Tool -and $Py) {
            $here = @(Run-Out $Py @($Tool, 'keys', '--os', 'windows'))
            if ($script:Rc -eq 0 -and $here.Count) {
                Write-Host 'These saved keys are here too:'
                $here | ForEach-Object { Write-Host "  $_" }
                $keys = (Read-Host 'Remove them as well? You will need to enter or make them again. [y/N]') -match '^(y|yes)$'
            }
        }
    }
    if ($beside) { Uninstall-Beside; return }
    $removed = @(); $left = @()
    $hadKeys = $false
    $HelperDir = Join-Path $Me '.claude\switchboard'
    $Sb = Join-Path $HelperDir 'sb.py'
    $helperLeft = $false
    if ($Tool) {
        New-Item -ItemType Directory -Force (Join-Path $Base 'uninstall') | Out-Null
        $copy = Join-Path $Base 'uninstall\leftovers.py'
        if ($Tool -ne $copy) { Copy-Item $Tool $copy -Force; $Tool = $copy }
    }

    # 1. the helper: Claude Code's hooks, status line and tools go back to how they were
    if (Test-Path $Sb) {
        $ok = $false; $out = @()
        if ($Py) { $out = @(Run-Out $Py @($Sb, 'uninstall')); $ok = ($script:Rc -eq 0) }
        if ($ok) {
            Remove-Item -Force $Sb -ErrorAction SilentlyContinue
            $removed += "the helper: its hooks, status line and tools are out of Claude Code ($Me\.claude)"
        } else {
            $helperLeft = $true
            $left += "$Sb  the helper, which could not take itself out of Claude Code$(if ($out.Count) { ": $($out -join ' ')" }). Its hooks may still be in Claude Code. To try again, run: `"$(if ($Py) { $Py } else { 'python' })`" `"$Sb`" uninstall"
        }
    }

    # 2. switchboard-node, which links this PC to a server. (Stopping it here does not stop what it started, so this
    #    goes on in a terminal that Switchboard opened.)
    $Node = Join-Path $Base 'switchboard-node.exe'
    $nodeLeft = $false
    if (Test-Path $Node) {
        $out = @(); $ok = $false
        $hadKeys = (Test-Path (Join-Path $Me '.config\switchboard\device.key')) -or (Test-Path (Join-Path $Me '.local\share\switchboard\paired.json'))
        $nodeArgs = @('uninstall'); if ($purge) { $nodeArgs += '--purge' }  # (its key and its paired devices stay unless --purge)
        $out = @(Run-Out $Node $nodeArgs); $ok = ($script:Rc -eq 0)
        if ($ok) { $removed += 'switchboard-node, which linked this PC to a server'; $removed += $out | ForEach-Object { "  $_" } }
        else { $nodeLeft = $true; $left += "$Node  it could not remove itself. Run: `"$Node`" uninstall"; $left += $out | ForEach-Object { "  $_" } }
    }

    # 3. the server, its hub and downloads, and the logon tasks that start them (only the ones that start this one)
    Stop-Parts
    if (Test-Path $App) { $removed += 'the server and its downloads' }
    $gone = @()
    foreach ($t in $Tasks) {
        $here = Task-Here $t
        if ($here) { Run-Out 'schtasks' @('/Delete', '/TN', $t, '/F') | Out-Null }
        $l = Task-Left $t $here
        if ($l) { $left += $l } elseif ($here) { $gone += $t }
    }
    if ($gone.Count) { $removed += "the logon tasks $($gone -join ', '), which started them" }

    # 4. the app, through its own uninstaller when it is here
    $AppUn = Join-Path $env:LOCALAPPDATA 'Programs\Switchboard\Uninstall Switchboard.exe'
    if (Test-Path $AppUn) {
        $a = @('--uninstall', '--quiet'); if ($purge) { $a += '--remove-data' }
        try { $p = Start-Process -FilePath $AppUn -ArgumentList $a -Wait -PassThru; $ok = ($p.ExitCode -eq 0) } catch { $ok = $false }
        if ($ok) { $removed += 'the Switchboard app' } else { $left += "$(Split-Path $AppUn)  the app. Remove it in Settings, Apps." }
    }

    # 5. settings, history, logs, copies, keys, and what stays whatever is asked for
    $swept = $false
    if ($Tool -and $Py) {
        $a = @($Tool, 'sweep', '--os', 'windows')
        if ($purge) { $a += '--purge' }
        if ($keys) { $a += '--keys' }
        if ($helperLeft) { $a += '--helper-stays' }
        foreach ($l in @(Run-Out $Py $a)) {
            $how, $what = $l -split "`t", 2
            if ($how -eq 'removed') { $removed += $what } elseif ($how -eq 'left') { $left += $what } elseif ($how -eq 'ok') { $swept = $true }
        }
    }
    if (-not $swept) {
        foreach ($d in @(@($Cfg, 'settings and keys'), @((Join-Path $Me '.local\share\switchboard'), 'history and logs'), @($HelperDir, "the helper's own files"))) {
            if (Test-Path $d[0]) { $left += "$($d[0])  $($d[1]), which may still be there" }
        }
        $left += "Not every place could be checked (the list needs Python and the server's own files). Install Switchboard again and run this again."
    }

    # 6. this folder, with Switchboard's own Python, which nothing uses now (a program still running from it is
    #    stopped first)
    $OwnPy = Join-Path $Base 'python'
    $keep = @()
    if ($nodeLeft) { $keep += 'switchboard-node*' }
    if (Test-Path $OwnPy) {
        if ($helperLeft) { $keep += 'python'; $left += "$OwnPy  Switchboard's own Python, which the helper still uses" }
        else {
            Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath -like "$OwnPy\*" -and $_.ProcessId -ne $PID } |
                ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
            $removed += "Switchboard's own Python"
        }
    }
    # (the real folder is Switchboard's alone, the app's cache and logs included; one named in SWITCHBOARD_BASE may
    # have been there before)
    $mine = if ($IsRealBase) { @('*') } else { $BaseNames }
    $go = @(Get-ChildItem -Force $Base -ErrorAction SilentlyContinue | ForEach-Object { $_.Name } |
        Where-Object { $n = $_; ($mine | Where-Object { $n -like $_ }) -and -not ($keep | Where-Object { $n -like $_ }) })
    if ($go.Count) { Remove-Names $go }
    $rest = @(Get-ChildItem -Force $Base -ErrorAction SilentlyContinue | Where-Object { $n = $_.Name; -not ($keep | Where-Object { $n -like $_ }) } | ForEach-Object { $_.Name })
    if ($rest.Count) { $left += "$Base  could not be removed, or is not Switchboard's: $($rest -join ', ')" }
    elseif (-not $keep.Count) {
        Remove-Item -Force $Base -ErrorAction SilentlyContinue
        if (Test-Path $Base) { $left += "$Base  could not be read or removed" }
    }
    $removed += 'the switchboard command (switchboard.ps1)'

    Write-Host 'Switchboard is removed from this PC.'
    Write-Host 'Removed:'
    $removed | ForEach-Object { Write-Host "  $_" }
    if ($left.Count) {
        Write-Host 'Left on this PC:'
        $left | ForEach-Object { Write-Host "  $_" }
        if (-not $purge) { Write-Host 'Settings, history and keys are kept in case you install it again. Delete those folders if you do not want them.' }
    } else { Write-Host 'Nothing of Switchboard is left on this PC.' }
    if ($purge -and $hadKeys -and -not (Test-Path (Join-Path $Me '.config\switchboard\device.key'))) {
        Write-Host "This computer's key and its list of paired devices are removed: every device that was paired with this computer will need to pair again."
    }
    Write-Host 'Your other computers each have their own copy. Run this on them too.'
}

switch ($Verb) {
    'start' { Start-Parts; Start-Sleep 3; Status }
    'stop-setup' {
        if (-not $IsRealBase) { exit 1 }
        function Check-SetupTask([string]$name) {
            $action = Task-Runs $name
            if (-not $action) {
                if (Task-Left $name $true) { exit 1 }
                return $false
            }
            if ($action -ne ('wscript.exe"' + (Join-Path $Base "$name.vbs") + '"')) { exit 1 }
            $expected = [Environment]::GetEnvironmentVariable("SB_SETUP_$name")
            if (-not $expected -or $expected -eq 'none') { exit 1 }
            $scheduler = New-Object -ComObject Schedule.Service
            $scheduler.Connect()
            $xml = [string]$scheduler.GetFolder('\').GetTask($name).Xml
            $sha = [Security.Cryptography.SHA256]::Create()
            try { $actual = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($xml))) }
            finally { $sha.Dispose() }
            if ($actual -cne $expected) { exit 1 }
            return $true
        }
        $owned = @($Tasks | Where-Object { Check-SetupTask $_ })
        function Setup-Processes {
            $server = [regex]::Escape("$App\server\server.py")
            $downloads = [regex]::Escape("$App\server\downloads.py")
            Get-CimInstance Win32_Process -Filter "Name = 'python.exe' OR Name = 'pythonw.exe' OR Name = 'switchboard-hub.exe'" |
                Where-Object {
                    $line = ([string]$_.CommandLine).Trim()
                    if ($_.ExecutablePath -eq $HubExe -or
                        $line -match ('^(?:"[^"]+"|\S+)\s+-u\s+"?' + $server + '"?$') -or
                        $line -match ('^(?:"[^"]+"|\S+)\s+"?' + $downloads + '"?\s+--port\s+\d+\s+--directory\s+"?' + [regex]::Escape($Dl) + '"?$')) { $true }
                    elseif ($line -match $server -or $line -match $downloads) { throw "Could not identify the server process." }
                }
        }
        $parts = @(Setup-Processes)
        $children = @(Announcer | Where-Object {
            $d = $_
            @($parts | Where-Object { $d.ParentProcessId -eq $_.ProcessId -and $_.CreationDate -and $d.CreationDate -gt $_.CreationDate }).Count
        })
        foreach ($t in $owned) {
            if (Check-SetupTask $t) {
                Run-Out 'schtasks' @('/Delete', '/TN', $t, '/F') | Out-Null
                if (Task-Left $t $true) { exit 1 }
            }
        }
        $parts + $children | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
        if (@(Setup-Processes).Count) { exit 1 }
    }
    'stop' { Stop-Parts; Write-Host 'Stopped.' }
    'restart' { Stop-Parts; Start-Sleep 1; Start-Parts; Start-Sleep 3; Status }
    'status' { Status }
    'logs' { foreach ($p in 'server', 'hub', 'downloads', 'node') { $f = Join-Path $Logs "$p.log"; if (Test-Path $f) { "== $p"; @("$f.1", $f) | Where-Object { Test-Path $_ } | ForEach-Object { Get-Content $_ -Tail 30 } | Select-Object -Last 30 } } }
    'setup' { & $Py (Join-Path $App 'install\setup.py') @Rest }
    'link' { Link }
    'keys' { Keys }
    { $_ -in 'code', 'pair', 'devices', 'forget', 'home' } { Node-Cmd }
    'uninstall' { Uninstall }
    default { Write-Host 'usage: switchboard.ps1 start|stop|restart|status|logs|setup|link|keys on|only|off|status|code|pair <code-or-link>|devices|forget <name>|home status|move|backup|restore|uninstall [--purge]'; exit 2 }
}
