# The Windows half of clean-paths.sh and artifact_paths.py, used by windows-build.ps1. Windows PowerShell 5.1
# compatible, and plain enough to be tested with PowerShell 7 on Linux (tests/test_clean_paths.py).

# Writes the cargo config that keeps this computer's folders out of the programs (clean-paths.sh says how and why).
# The last match wins, so the home folder comes first and what is in it after.
function Write-CleanPaths([string]$Root, [string]$HomeDir, [string]$CargoHome, [string]$Sysroot, [string]$Out) {
    # As a Windows target's own flags, cargo adds these to the ones in .cargo\config.toml. RUSTFLAGS would replace them.
    $flags = foreach ($p in @($HomeDir, '/build'), @($Sysroot, '/rust'), @($CargoHome, '/cargo'), @($Root, '/switchboard')) {
        if ($p[0].Contains("'")) { throw "a folder with ' in its name can't be used for a release build" }
        "  '--remap-path-prefix=$($p[0])=$($p[1])',"
    }
    $text = "[target.'cfg(all())']`nrustflags = [`n" + ($flags -join "`n") + "`n]`n"
    # (UTF-8 without a byte order mark; Set-Content in 5.1 writes the old code page)
    [System.IO.File]::WriteAllText($Out, $text, (New-Object System.Text.UTF8Encoding $false))
}

# How many home folder paths a program has in it, as plain text or UTF-16. The names that are nobody's are the ones
# in artifact_paths.py, which looks inside archives too and checks every file again before anything is published.
function Measure-HomePaths([string]$Path, [string]$HomeDir) {
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $ok = 'you|yourname|shared|public|example|foo|runner|linuxbrew|administrator|admini~1'
    $rx = New-Object System.Text.RegularExpressions.Regex ('(?:/home/|/Users/|(?i::/users/|\\users\\))\\?' +  # leakscan: allow
        '(?!(?i:' + $ok + ')[/\\\x00"''`])(?!status|move|stay|checked|backup|restore|receive|commit|discard|holds|left)' +
        '[^/\\:*?"''`<>|\x00-\x1f$%{ .\ufffd][^/\\:*?"''`<>|\x00-\x1f\ufffd]{0,63}[/\\\x00"''`]')
    # Latin-1 keeps every byte. UTF-16 text can start at an even or an odd place.
    $latin = [System.Text.Encoding]::GetEncoding(28591)
    $wide = [System.Text.Encoding]::Unicode
    $n = 0
    foreach ($text in $latin.GetString($bytes), $wide.GetString($bytes), $wide.GetString($bytes, 1, $bytes.Length - 1)) {
        $n += $rx.Matches($text).Count
        if ($HomeDir -and $text.IndexOf($HomeDir, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { $n++ }
    }
    return $n
}
