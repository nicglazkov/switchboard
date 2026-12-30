# Install the Switchboard helper on a Windows PC that runs coding agents, and link it to your server.
# No admin rights needed (except to let the server in over ssh as an administrator; see -SshKey).
# Usually pasted from the server's setup, in PowerShell:
#
#   & ([scriptblock]::Create((iwr -UseBasicParsing http://<server>:8131/install-agent.ps1).Content)) -Server <server> -Code <code>
#
#   -Server ADDR    the Switchboard server (an address or name; its downloads are at http://ADDR:8131)
#   -DownloadsPort N, -HubPort N   the server's downloads and hub, when they aren't on 8131 and 8132 (the line from
#                   Add a computer has these when they are needed)
#   -Code CODE      link with this code from Add a computer (no ssh into this PC)
#   -Pair CODE      join a home computer that uses keys, with the code or the link "switchboard code" printed
#                   there (no address to type; needs -Node PATH, or -Server ADDR to download the node)
#   -Relay URL      with -Pair: the relay to find the home computer through, when a code needs one
#   -SshKey "KEY"   let the server in over ssh with this public key, limited to the helper (no shell)
#   -Name ID        this PC's id (lowercase letters and digits; default: from its name)
#   -Label NAME     this PC's name in Switchboard (default: its own name)
#   -Sb PATH        use this sb.py instead of downloading one
#   -Node PATH      use this switchboard-node.exe instead of downloading one
#   -Update         replace a helper that is already here (by default it is kept)
#
# Python: the helper runs with Switchboard's own Python, in %LOCALAPPDATA%\Switchboard\python. When that is not here
# yet it is downloaded from the server (http://ADDR:8131/python/, checked against the SHA256SUMS there). This PC's
# own Python (3.9 or newer) is used only when the server has none for Windows, or when that one does not run here.
param(
    [string]$Server = '',
    [string]$Code = '',
    [string]$SshKey = '',
    [string]$Name = '',
    [string]$Label = '',
    [string]$Sb = '',
    [string]$Node = '',
    [string]$Pair = '',
    [string]$Relay = '',
    [ValidateRange(1, 65535)][int]$DownloadsPort = 8131,
    [ValidateRange(1, 65535)][int]$HubPort = 8132,
    [switch]$Bundled,
    [switch]$Update
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest is many times slower with its progress bar

function Say([string]$m) { Write-Host $m }
# Runs a block with programs in it. Windows PowerShell 5 takes what a program prints as an error, and `2>` catches, for an
# error of this script, and stops at it; not in here.
function Quietly([scriptblock]$do) { $ErrorActionPreference = 'Continue'; & $do }
function Die([string]$m) { Write-Host "install-agent: $m" -ForegroundColor Red; throw "install-agent: $m" }
# What OpenSSH opens here, '' when nothing is set. (From the 64-bit registry, also when this PowerShell is a 32-bit one.)
function SshShell {
    try { $k = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', 'Registry64').OpenSubKey('SOFTWARE\OpenSSH') } catch { $k = $null }
    if ($k) { return [string]$k.GetValue('DefaultShell') }
    return ''
}

if ($Server -and $Server -notmatch '^[A-Za-z0-9][A-Za-z0-9.:_-]*$|^\[[0-9A-Fa-f:.]+\]$') { Die '-Server takes an address or a name, like 10.0.0.5 or studio.local' }
if ($Code -and $Code -notmatch '^[A-Za-z0-9-]{4,20}$') { Die '-Code takes the code shown in Add a computer' }
if (($Code -or $SshKey) -and -not $Server -and -not $Node) { Die '-Code needs -Server (where to link)' }
# -Pair: a short code (letters, digits and dashes) or a switchboard://pair/ link. Checked before anything is changed.
if ($Pair -and $Code) { Die '-Pair and -Code are two ways to join: use one.' }
if ($Pair -and ($Pair.Length -gt 2000 -or $Pair -notmatch '^[A-Za-z0-9-]{4,40}$|^switchboard://pair/[A-Za-z0-9?&=%._~:/+-]+$')) { Die '-Pair takes the code or the link that "switchboard code" printed on the home computer' }
if ($Relay -and -not $Pair) { Die '-Relay goes with -Pair' }
if ($Relay -and $Relay -notmatch '^https?://[\]\[A-Za-z0-9.:_-]+(/[A-Za-z0-9._~:/%-]*)?$') { Die "-Relay takes a relay's address, like https://relay.example.com" }
if ($Pair -and -not $Node -and -not $Server) { Die '-Pair needs switchboard-node: pass -Node PATH, or -Server ADDR to download it from a home computer that still answers by address.' }

$Dl = if ($Server) { "http://${Server}:$DownloadsPort/node" } else { '' }
$Tmp = Join-Path ([IO.Path]::GetTempPath()) ("switchboard-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $Tmp | Out-Null

# ---------------------------------------------------------------- Python
# Switchboard's own Python, in %LOCALAPPDATA%\Switchboard\python. An archive is unpacked beside it, tried, and moved
# into place; one that is here already and is the same build (its .pin) is kept as it is. When the folder cannot be
# replaced because a program still runs from it, the one that is here stays.
$OwnPy = Join-Path (Join-Path $env:LOCALAPPDATA 'Switchboard') 'python'
function PyRuns([string]$exe) {
    try { Quietly { & $exe -c 'import sys, ssl, hashlib; sys.exit(0 if sys.version_info >= (3, 9) else 1)' 2>$null | Out-Null }; return ($LASTEXITCODE -eq 0) } catch { return $false }
}
function OwnPython([string]$archive, [string]$pin) {
    $exe = Join-Path $OwnPy 'python.exe'
    $has = (Test-Path $exe) -and (PyRuns $exe)
    $same = $has -and ((Get-Content (Join-Path $OwnPy '.pin') -ErrorAction SilentlyContinue | Select-Object -First 1) -eq $pin)
    if ($same) { return $exe }
    if ((Get-FileHash -Algorithm SHA256 $archive).Hash.ToLower() -ne $pin.ToLower()) { Die 'Python for this PC did not match its checksum; nothing was changed.' }
    $stage = "$OwnPy.stage." + [guid]::NewGuid().ToString('N')
    $new = Join-Path $stage 'new'
    $previous = Join-Path $stage 'previous'
    try {
        New-Item -ItemType Directory -Force $new | Out-Null
        Quietly { & tar.exe -xzf $archive -C $new --strip-components 1 2>$null | Out-Null }
        if ($LASTEXITCODE -ne 0 -or -not (PyRuns (Join-Path $new 'python.exe'))) {
            if ($has) { return $exe }
            Say "(Switchboard's own Python does not run on this PC, so this PC's own is used.)"
            return $null
        }
        Set-Content -LiteralPath (Join-Path $new '.pin') -Value $pin -Encoding ascii
        if (Test-Path -LiteralPath $OwnPy) { [IO.Directory]::Move($OwnPy, $previous) }
        [IO.Directory]::Move($new, $OwnPy)
        Remove-Item -LiteralPath $previous -Recurse -Force -ErrorAction SilentlyContinue
        return $exe
    } finally {
        if ((Test-Path -LiteralPath $previous) -and -not (Test-Path -LiteralPath $OwnPy)) {
            try { [IO.Directory]::Move($previous, $OwnPy) }
            catch { Write-Warning "Restore the previous Python from $previous" }
        }
        Remove-Item -LiteralPath $new -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $previous) { Write-Warning "Kept the previous Python in $previous" }
        else { Remove-Item -LiteralPath $stage -Force -ErrorAction SilentlyContinue }
    }
}
function PinOf($sums, [string]$name) {
    # Older servers send the list as application/octet-stream.
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
    foreach ($l in ($sums -split "`n")) {
        $p = $l.Trim() -split '\s+', 2
        if ($p.Count -eq 2 -and $p[1].TrimStart('*') -eq $name) { return $p[0] }
    }
    return $null
}
$Py = $null
if ((Test-Path (Join-Path $OwnPy 'python.exe')) -and (PyRuns (Join-Path $OwnPy 'python.exe'))) { $Py = Join-Path $OwnPy 'python.exe' }
elseif ($Bundled) {
    $dir = Join-Path $PSScriptRoot '..\..\python'
    $pyName = 'python-windows-x86_64.tar.gz'
    $pin = PinOf (Get-Content -Raw (Join-Path $dir 'SHA256SUMS')) $pyName
    if ($pin -notmatch '^[0-9a-f]{64}$') { Die 'Missing Python checksum. Reinstall Switchboard.' }
    $Py = OwnPython (Join-Path $dir $pyName) $pin
    if (-not $Py) { Die 'Switchboard Python could not start. Reinstall Switchboard.' }
}
elseif ($Server -and [Environment]::Is64BitOperatingSystem) {
    try {
        $pyName = 'python-windows-x86_64.tar.gz'
        $pin = PinOf (Invoke-WebRequest -UseBasicParsing -Uri "http://${Server}:$DownloadsPort/python/SHA256SUMS" -TimeoutSec 30).Content $pyName
        if ($pin) {
            Say "Downloading Switchboard's Python for this PC..."
            Invoke-WebRequest -UseBasicParsing -Uri "http://${Server}:$DownloadsPort/python/$pyName" -OutFile (Join-Path $Tmp $pyName) -TimeoutSec 600
            $Py = OwnPython (Join-Path $Tmp $pyName) $pin
        }
    } catch {
        if ("$_" -like '*checksum*') { Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue; throw }
        $Py = $null  # the server has none to give: this PC's own is looked for below
    }
}
# The Microsoft Store puts a "python" that only opens the Store; ask each candidate for its version instead.
foreach ($c in @('python', 'py')) {
    if ($Py) { break }
    $cmd = Get-Command $c -ErrorAction SilentlyContinue
    if (-not $cmd) { continue }
    $args0 = @(); if ($c -eq 'py') { $args0 = @('-3') }
    # (no double quotes in it: Windows PowerShell drops them)
    try { $v = Quietly { & $cmd.Source @args0 -c 'import sys; print(sys.version_info[0] * 100 + sys.version_info[1])' 2>$null } } catch { $v = $null }
    if ("$v" -match '^\d+$' -and [int]"$v" -ge 309) {
        # (as base64: a path with letters outside plain English comes back wrong through a pipe)
        $Py = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String((& $cmd.Source @args0 -c 'import base64, sys; print(base64.b64encode(sys.executable.encode()).decode())').Trim()))
        break
    }
}
if (-not $Py) {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
    Say 'Python 3 is not installed, and the server has none to give this PC. The agent is a Python program (3.9 or newer).'
    Say 'Install it with:  winget install -e --id Python.Python.3.12'
    Say '(or from https://www.python.org/downloads/, ticking "Add python.exe to PATH"), then open a new PowerShell and run this again.'
    return  # not exit: pasted as a script block, exit would close the person's PowerShell
}
Say "Python at $Py"

function Fetch([string]$url, [string]$file) {
    Say "Downloading $(Split-Path -Leaf $file)..."
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $file -TimeoutSec 120
}
function SumsOk([string]$file, [string]$name) {
    if (-not $Dl) { return $true }
    try { $sums = (Invoke-WebRequest -UseBasicParsing -Uri "$Dl/SHA256SUMS" -TimeoutSec 30).Content } catch { Say '(no SHA256SUMS on the server; not checked)'; return $true }
    $want = PinOf $sums $name
    # A list with no line for this file does not vouch for it: whoever can change the file can drop its line.
    if (-not $want) { Say "(the server's SHA256SUMS has no line for $name)"; return $false }
    return (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower() -eq $want.ToLower()
}

try {
    # ------------------------------------------------------------ the agent (sb.py)
    $SbDir = Join-Path $HOME '.claude\switchboard'
    $SbPath = Join-Path $SbDir 'sb.py'
    New-Item -ItemType Directory -Force $SbDir | Out-Null
    if ((Test-Path $SbPath) -and -not $Update) {
        Say "The agent is here already ($SbPath); keeping it. Use -Update to replace it."
    } else {
        $new = Join-Path $Tmp 'sb.py'
        $repoSb = if ($PSScriptRoot) { Join-Path $PSScriptRoot '..\..\agent\sb.py' } else { '' }
        if ($Sb) { Copy-Item $Sb $new }
        elseif ($repoSb -and (Test-Path $repoSb)) { Copy-Item $repoSb $new }
        elseif ($Dl) { try { Fetch "$Dl/sb.py" $new } catch { Die "could not download the agent from $Dl/sb.py. Is the server running?" } }
        else { Die 'where is the agent? Pass -Server (to download it) or -Sb PATH.' }
        if (-not (SumsOk $new 'sb.py')) { Die "the agent from $Dl did not match its checksum; nothing was changed." }
        & $Py -m py_compile $new
        if ($LASTEXITCODE -ne 0) { Die "the agent did not compile with $Py." }
        # In one step, so a copy cut short never leaves half an agent where Claude Code's hooks run it.
        Copy-Item $new "$SbPath.new" -Force
        Move-Item "$SbPath.new" $SbPath -Force
        & $Py $SbPath install
        if ($LASTEXITCODE -ne 0) { Die "the helper setup failed. Fix the error above and run this again with -Update." }
        Say "Agent installed: Claude Code's hooks, status line and the switchboard MCP server are set up in $HOME\.claude."
    }

    # ------------------------------------------------------------ link with a code, or pair with a key
    # -Code is the hub's code and its address; -Pair is a home computer's code or link, and the node finds the
    # home computer by its key. Either way the node is then set to run at logon.
    if ($Code -or $Pair) {
        $exe = Join-Path $Tmp 'switchboard-node.exe'
        if ($Node) { Copy-Item $Node $exe }
        else {
            try { Fetch "$Dl/switchboard-node.exe" $exe } catch { Die 'the server has no switchboard-node for Windows yet. Add this PC over ssh instead (see docs/install.md).' }
            if (-not (SumsOk $exe 'switchboard-node.exe')) { Die "switchboard-node.exe from $Dl did not match its checksum; nothing was changed." }
        }
        Unblock-File $exe -ErrorAction SilentlyContinue
        if ($Pair) {
            if ($Relay) {
                & $exe relay $Relay
                if ($LASTEXITCODE -ne 0) { Die 'the relay could not be set (see above); nothing was paired.' }
            }
            $pairArgs = @('pair', $Pair)
            # (the name shown on the home computer; its id there is made from it)
            if ($Label) { $pairArgs += @('--name', $Label) } elseif ($Name) { $pairArgs += @('--name', $Name) }
            & $exe @pairArgs
            if ($LASTEXITCODE -ne 0) { Die "pairing failed (see above). A code or a link works once, for a few minutes: get a new one with 'switchboard code' on the home computer." }
        } else {
            $pairArgs = @('pair', "${Server}:$HubPort", $Code)
            if ($Name) { $pairArgs += @('--name', $Name) }
            if ($Label) { $pairArgs += @('--label', $Label) }
            & $exe @pairArgs
            if ($LASTEXITCODE -ne 0) { Die "linking failed (see above). Codes work once, for 10 minutes: get a new one with 'switchboard setup --code' on the server." }
        }
        & $exe install
        if ($LASTEXITCODE -ne 0) { Die 'the link is saved, but the node could not be set to run at logon (see above).' }
    }

    # ------------------------------------------------------------ let the server in over ssh
    if ($SshKey) {
        if ($SshKey -notmatch '^(ssh-ed25519|ssh-rsa|ecdsa-sha2-\S+) [A-Za-z0-9+/=]+( \S+)?$') { Die '-SshKey takes a public key line (ssh-ed25519 ...), pasted exactly' }
        $body = ($SshKey -split ' ')[1]
        # What OpenSSH opens for the line reads the two paths: cmd, unless DefaultShell says another. A name with one of
        # these signs in it is refused. It could run as a command if that setting changes, and cmd can't be told to leave
        # a % alone. (\" is a quote inside the ones around the whole command. PowerShell needs an & before a quoted program.)
        $opens = SshShell
        $posh = $opens -match '(powershell|pwsh)(\.exe)?$'
        $bash = $opens -and -not $posh -and $opens -notmatch 'cmd(\.exe)?$'
        $paths = @($Py, $SbPath | ForEach-Object { $_ -replace '\\', '/' })
        foreach ($p in $paths) {
            if ($p -match '[$`%"\u201C-\u201E]' -or ($bash -and $p -match '[\u2018-\u201B]')) {
                Die "-SshKey can't be used here, because of the $($Matches[0]) in $p. The key was not added. Linking with a code works: run this with -Code in place of -SshKey."
            }
        }
        $quoted = @($paths | Where-Object { $_ -notmatch '^[\w:/.~-]+$' }).Count -gt 0
        $run = @(foreach ($p in $paths) {
            if (-not $quoted) { $p }
            elseif ($posh) { "'" + [Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($p) + "'" }
            elseif ($bash) { "'" + ($p -replace "'", "'\''") + "'" }
            else { "\`"$p\`"" }
        })
        if ($posh -and $quoted) { $run = @('&') + $run }
        $line = "command=`"$($run -join ' ') rpc`",no-port-forwarding,no-agent-forwarding,no-X11-forwarding $SshKey"
        # Windows' OpenSSH reads an administrator's keys from one shared file, and only an administrator can write it.
        $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
                 ((whoami /groups) -match 'S-1-5-32-544')
        $file = if ($admin) { Join-Path $env:ProgramData 'ssh\administrators_authorized_keys' } else { Join-Path $HOME '.ssh\authorized_keys' }
        try {
            New-Item -ItemType Directory -Force (Split-Path $file) | Out-Null
            $keep = @(); if (Test-Path $file) { $keep = @(Get-Content $file -Encoding UTF8 | Where-Object { $_ -notmatch [regex]::Escape($body) }) }
            # (sshd reads UTF-8, with no mark at the start: the line has this person's folder in it)
            [IO.File]::WriteAllLines($file, [string[]](@($keep) + $line), (New-Object Text.UTF8Encoding $false))
            if ($admin) { icacls $file /inheritance:r /grant 'Administrators:F' /grant 'SYSTEM:F' | Out-Null }
            Say 'The server can now reach the agent here over ssh (and nothing else).'
            if ($quoted) { Say "This is for the program that OpenSSH opens now. If you change OpenSSH's DefaultShell later, run this again." }
        } catch {
            Say "Could not write $file ($($_.Exception.Message))."
            Say 'This account is an administrator, so the key goes in that shared file: run this again in PowerShell opened with "Run as administrator".'
            throw
        }
        if (-not (Get-Service sshd -ErrorAction SilentlyContinue)) {
            Say 'The OpenSSH server is not installed. As an administrator, run:'
            Say '  Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0; Set-Service sshd -StartupType Automatic; Start-Service sshd'
        }
        Say "Back on the server, add it as $env:USERNAME@$env:COMPUTERNAME."
    }

    Say ''
    if ($Code -or $Pair) { Say 'Done. This PC shows up in Switchboard within a minute.' }
    elseif (-not $SshKey) { Say 'Helper ready. To link this PC, open Settings, Computers, Add a computer and paste the PowerShell line here.' }
    Say 'To start chats, install and sign in to the coding agent you want to use on this PC.'
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
