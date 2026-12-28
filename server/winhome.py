"""Controls for the signed-in user's standard Windows installation."""
import os
from pathlib import Path
import subprocess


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


def login(on=None):
    if on is not None and type(on) is not bool:
        raise ValueError('Choose on or off.')
    change = 'read' if on is None else ('on' if on else 'off')
    try:
        r = subprocess.run(shell() + ['-Command', TASKS], env=dict(os.environ, SB_LOGIN_CHANGE=change),
                           capture_output=True, text=True, errors="replace", timeout=8, creationflags=0x08000000)
        if r.returncode == 0 and r.stdout.strip() in ('on', 'off'):
            return r.stdout.strip() == 'on'
    except (OSError, subprocess.SubprocessError):
        pass
    return None
