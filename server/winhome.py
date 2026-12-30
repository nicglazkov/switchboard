"""Controls for the signed-in user's standard Windows installation."""
import os
from pathlib import Path
import subprocess
import threading
import time


def installed(here, env):
    if not env.get('LOCALAPPDATA') or env.get('SWITCHBOARD_BASE'):
        return None
    base = Path(env['LOCALAPPDATA']) / 'Switchboard'
    try:
        if not base.is_absolute() or here.resolve() != (base / 'app' / 'server').resolve():
            return None
    except (OSError, RuntimeError):
        return None
    try:
        (base / 'by-hand.txt').stat()
    except FileNotFoundError:
        return base if (base / 'switchboard.ps1').is_file() else None
    except OSError:
        pass
    return None


def shell():
    if not os.environ.get('SystemRoot'):
        raise OSError('SystemRoot is unavailable')
    return [str(Path(os.environ['SystemRoot']) / 'System32/WindowsPowerShell/v1.0/powershell.exe'),
            '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass']


# Only change the LogonTrigger, never disable demand starts. Validate the entire
# set before changing anything. All task names and paths come from this install.
TASKS = r'''
$ErrorActionPreference = 'Stop'
$base = Join-Path $env:LOCALAPPDATA 'Switchboard'
$svc = New-Object -ComObject Schedule.Service
$svc.Connect()
$folder = $svc.GetFolder('\')
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$names = @('SwitchboardServer', 'SwitchboardDownloads')
if (Test-Path (Join-Path $base 'switchboard-hub.exe')) { $names += 'SwitchboardHub' }
$jobs = foreach ($name in $names) {
    $task = $folder.GetTask($name)
    $d = $task.Definition
    $path = Join-Path $base "$name.vbs"
    $owner = $d.Principal.UserId
    if ($owner -ne $sid) {
        $owner = ([Security.Principal.NTAccount]::new($owner)).Translate([Security.Principal.SecurityIdentifier]).Value
    }
    if (-not $task.Enabled -or $d.Actions.Count -ne 1 -or $d.Triggers.Count -ne 1 -or
        $d.Triggers.Item(1).Type -ne 9 -or $owner -ne $sid -or
        $d.Actions.Item(1).Path -ne 'wscript.exe' -or $d.Actions.Item(1).Arguments.Trim('"') -ne $path -or
        -not (Test-Path -LiteralPath $path)) { throw 'Unexpected task' }
    $task
}
if ($env:SB_LOGIN_CHANGE -ne 'read') {
    $changed = @{}
    try {
        foreach ($job in $jobs) {
            $d = $job.Definition
            $trigger = $d.Triggers.Item(1)
            $want = ($env:SB_LOGIN_CHANGE -eq 'on')
            if ($trigger.Enabled -eq $want) { continue }
            $changed[$job.Name] = $job.Definition
            $trigger.Enabled = $want
            $null = $folder.RegisterTaskDefinition($job.Name, $d, 4, $sid, $null, 3)
        }
    } catch {
        foreach ($name in $changed.Keys) {
            try { $null = $folder.RegisterTaskDefinition($name, $changed[$name], 4, $sid, $null, 3) } catch {}
        }
        throw 'Could not change the sign-in tasks'
    }
}
$states = @($jobs | ForEach-Object { $folder.GetTask($_.Name).Definition.Triggers.Item(1).Enabled } | Select-Object -Unique)
if ($states.Count -ne 1) { throw 'Different task settings' }
if ($states[0]) { 'on' } else { 'off' }
'''


# For display only. Actions always call login directly to verify task ownership.
_lock = threading.Lock()
_probe = None
_known = None  # the last answer, shown while the next check runs


def login_status():
    global _probe
    with _lock:
        if _probe is None or (_probe and time.monotonic() >= _probe[1]):
            result = []
            _probe = result

            def read():
                global _known
                value = login()
                with _lock:
                    if _probe is result:  # not one that a change of the setting has overtaken
                        _known = value
                    result.extend((value, time.monotonic() + 15))

            threading.Thread(target=read, daemon=True).start()
        if _probe:
            return _probe[0], False
        return _known, _known is None


def login(on=None):
    global _probe, _known
    try:
        return _login(on)
    finally:
        if on is not None:
            with _lock:
                _probe = _known = None


def _login(on):
    if on is not None and type(on) is not bool:
        raise ValueError('Choose on or off.')
    change = 'read' if on is None else ('on' if on else 'off')
    try:
        r = subprocess.run(shell() + ['-Command', TASKS], env=dict(os.environ, SB_LOGIN_CHANGE=change),
                           capture_output=True, text=True, errors="replace", timeout=30, creationflags=0x08000000)
        if r.returncode == 0 and r.stdout.strip() in ('on', 'off'):
            return r.stdout.strip() == 'on'
    except (OSError, subprocess.SubprocessError):
        pass
    return None


# An on-demand task has its own job. Run at the caller's privilege level,
# never save credentials, and remove the definition after launch. Deleting
# the definition does not terminate an already running instance.
MAINTENANCE = r"""
$ErrorActionPreference = 'Stop'
$svc = New-Object -ComObject Schedule.Service
$svc.Connect()
$folder = $svc.GetFolder('\')
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$d = $svc.NewTask(0)
$d.Principal.UserId = $sid
$d.Principal.LogonType = 3
$d.Principal.RunLevel = 0
$d.Settings.DisallowStartIfOnBatteries = $false
$d.Settings.StopIfGoingOnBatteries = $false
$d.Settings.ExecutionTimeLimit = 'PT1H'
$a = $d.Actions.Create(0)
$a.Path = $env:SB_PROGRAM
$a.Arguments = $env:SB_ARGUMENTS
$a.WorkingDirectory = $env:SB_FOLDER
$name = 'SwitchboardMaintenance-' + [guid]::NewGuid().ToString()
$task = $folder.RegisterTaskDefinition($name, $d, 2, $sid, $null, 3)
try {
    $run = $task.Run($null)
    for ($i=0; $i -lt 100; $i++) {
        if ($run.State -eq 4) { return }
        Start-Sleep -Milliseconds 100
        $run.Refresh()
    }
    throw 'Windows did not start maintenance.'
} finally { $folder.DeleteTask($name, 0) }
"""


def launch(argv, home, log_to):
    import sys
    # Use the windowless sibling of the installed interpreter
    # so neither maintenance nor its console children flash a window.
    python = Path(sys.executable).with_name('pythonw.exe')
    runner = ("import subprocess,sys; "
              f"out=open({str(log_to or os.devnull)!r},'ab'); "
              "subprocess.run(sys.argv[1:],stdin=subprocess.DEVNULL,stdout=out,"
              "stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)")
    args = subprocess.list2cmdline(['-I', '-c', runner, *argv])
    subprocess.run(shell() + ['-Command', MAINTENANCE], check=True, timeout=30, capture_output=True,
                   env=dict(os.environ, SB_PROGRAM=str(python), SB_ARGUMENTS=args, SB_FOLDER=str(home)),
                   creationflags=subprocess.CREATE_NO_WINDOW)
