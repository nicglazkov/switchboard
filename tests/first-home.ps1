# Exercise only the choice and fallback blocks, never register a task.
$ErrorActionPreference = 'Stop'
$source = Get-Content -Raw "$PSScriptRoot/../scripts/install/install-server.ps1"
$choice = $source.Substring($source.IndexOf('if ($Logon -and'), $source.IndexOf('# Run in this scope') - $source.IndexOf('if ($Logon -and'))
$choice = $choice.Replace('[Environment]::UserInteractive -and -not [Console]::IsInputRedirected', '$true')
$i = $source.IndexOf('if (-not ($NoTasks -or $Logon')
$fallback = $source.Substring($i, $source.IndexOf('$LoginWords =', $i) - $i)
function CheckChoice($existing, $PrevNoLogon, $answer, $expectedOff) {
    function Test-Path { $existing }
    function Read-Host { if ($existing) { throw 'update prompted' }; $answer }
    $Base = $App = $PSScriptRoot
    $NoLogon = $Logon = $false
    . ([scriptblock]::Create($choice + $fallback))
    if ($NoLogon -ne $expectedOff) { throw "wrong startup for $existing $PrevNoLogon $answer" }
}
CheckChoice $false $true y $false
CheckChoice $false $true n $true
CheckChoice $true $false '' $false
CheckChoice $true $true '' $true
