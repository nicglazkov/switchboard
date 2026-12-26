# Sourced by windows-build.ps1. signtool takes a password only on its command line, so the certificate is in this account's
# store while a file is signed. These two write down which ones that added, and take them out again. If the signing was
# killed, the next start does it. One that could not be taken out stays on the list.

function Save-LeftCerts([string]$file, [string[]]$thumbprints) {
    $all = @()
    if ([IO.File]::Exists($file)) { $all = @([IO.File]::ReadAllLines($file)) }
    $all = @(@($all) + @($thumbprints) | Where-Object { $_ } | Select-Object -Unique)
    [IO.File]::WriteAllLines($file, [string[]]$all)
}

function Clear-LeftCerts([string]$file) {
    if (-not [IO.File]::Exists($file)) { return }
    $left = @()
    foreach ($t in [IO.File]::ReadAllLines($file)) {
        if (-not $t) { continue }
        $cert = "Cert:\CurrentUser\My\$t"
        try { Remove-Item -LiteralPath $cert -DeleteKey } catch { }
        if ((Test-Path -LiteralPath $cert -ErrorAction SilentlyContinue)) { $left += $t }
    }
    if ($left) { [IO.File]::WriteAllLines($file, [string[]]$left) } else { [IO.File]::Delete($file) }
}
