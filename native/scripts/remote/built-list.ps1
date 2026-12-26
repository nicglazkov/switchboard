# Read by windows-build.ps1. A release is built once, unsigned, and approved. These two keep what was built, and take
# exactly that out again to sign it, so nothing is built a second time (docs/rebuild.md, Releasing).

# Copies the programs from $from to $dist\unsigned and lists them with their SHA-256 in $dist\unsigned.sha256.
function Save-Built([string]$from, [string]$dist, [string[]]$names) {
    $to = Join-Path $dist 'unsigned'
    if (Test-Path -LiteralPath $to) { Remove-Item -LiteralPath $to -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $to | Out-Null
    $lines = foreach ($n in $names) {
        Copy-Item -LiteralPath (Join-Path $from $n) -Destination $to -Force -ErrorAction Stop
        "$((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $to $n)).Hash.ToLower())  $n"
    }
    [IO.File]::WriteAllText((Join-Path $dist 'unsigned.sha256'), (($lines -join "`n") + "`n"))
}

# Puts them back in $to, if they are what $dist\approved.sha256 lists. Says whether it did.
function Restore-Built([string]$dist, [string]$to, [string[]]$names) {
    $list = Join-Path $dist 'approved.sha256'
    if (-not (Test-Path -LiteralPath $list)) { return $false }
    $want = @(Get-Content -LiteralPath $list | Where-Object { $_ })
    if ($want.Count -ne $names.Count) { return $false }
    foreach ($n in $names) {
        $p = Join-Path (Join-Path $dist 'unsigned') $n
        if (-not (Test-Path -LiteralPath $p)) { return $false }
        if ($want -notcontains "$((Get-FileHash -Algorithm SHA256 -LiteralPath $p).Hash.ToLower())  $n") { return $false }
    }
    foreach ($n in $names) { Copy-Item -LiteralPath (Join-Path (Join-Path $dist 'unsigned') $n) -Destination $to -Force -ErrorAction Stop }
    return $true
}
