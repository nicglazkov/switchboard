# Exercise argument binding and confirmation in a copy with no removal code.
$ErrorActionPreference = 'Stop'
$src = Get-Content -Raw "$PSScriptRoot/../scripts/install/switchboard.ps1"
if ($src.Contains('Uninstall Switchboard.exe')) { throw 'Home removal invokes the desktop uninstaller' }
$param = @($src -split "\n" | Where-Object { $_ -like 'param(*' })[0]
$i = $src.IndexOf('function Uninstall {')
$check = $src.Substring($i, $src.IndexOf('    if ($beside) { Uninstall-Beside', $i) - $i)
$check = $check.Replace('[Console]::IsInputRedirected', '$false').Replace('[Environment]::UserInteractive', '$true')
$mock = @'
$IsRealBase = $InBase = $true
$App = $Base = $pwd.Path
function Read-Host { $script:asked = $true; 'y' }
'@
$probe = [scriptblock]::Create($param + "`n" + $mock + "`n" + $check + "}`nUninstall")
$script:asked = $false
& $probe uninstall
if (-not $script:asked) { throw 'missing confirmation' }
$script:asked = $false
& $probe uninstall --yes
if ($script:asked) { throw 'unexpected confirmation' }
