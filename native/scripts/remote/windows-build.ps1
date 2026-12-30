# Runs ON the Windows build host (called by scripts/build-windows.sh). Unpacks the source tarball, builds
# Switchboard.exe and the installer, checks both are GUI-subsystem exes with their icon, version info and manifest,
# and that neither needs the Visual C++ runtime DLLs (the CRT is linked in, see native/.cargo/config.toml). Then:
#   dist\Switchboard-Setup-<version>.exe   the installer with the app attached (switchboard-install --make-setup)
#   dist\Switchboard-windows.zip           Switchboard.exe and THIRD-PARTY-NOTICES.txt, for the in-app updater
#   dist\switchboard-node.exe              what links a PC to a server (Add a machine)
#   dist\switchboard-hub.exe               the hub, for a home computer on Windows (install-server.ps1)
#   dist\symbols\<version>-<build>\        the .pdb files with their exes, outside both downloads
# Signs only when SB_WIN_SIGN_CERT is set (see the marked block). Never launches the app. Windows PowerShell 5.1
# compatible.
param([string]$Root = "$env:USERPROFILE\src\switchboard-native", [string]$Tarball = "$Root.tar.gz")

$ErrorActionPreference = 'Continue'
$root = $Root -replace '/', '\'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

function Fail([string]$msg) { Write-Output "windows: FAILED: $msg"; exit 1 }

# Fresh sources every time; keep target\ (incremental cache) and dist\. The folder is emptied for that, so first make
# sure it is a build folder: the same rules as scripts/remote-dir.sh.
$mark = '.switchboard-build'
function Test-BuildFolder([string]$path, [string]$homeDir) {
    # Says what is wrong with the folder, or nothing when it may be emptied.
    $sep = [IO.Path]::DirectorySeparatorChar
    $h = $homeDir.TrimEnd('\', '/') + $sep
    if (-not $homeDir -or -not $path) { return 'no folder was given' }
    if (($path -split '[\\/]') -contains '..' -or ($path -split '[\\/]') -contains '.') { return "$path has . or .. in it" }
    $full = [IO.Path]::GetFullPath($path)
    if (-not $full.StartsWith($h, [StringComparison]::OrdinalIgnoreCase)) { return "$path is not under the home folder" }
    if ($full.Substring($h.Length) -notmatch '^(src[\\/]|switchboard-|sb-)[A-Za-z0-9._][A-Za-z0-9._\\/-]*$') {
        return "$path is not src\<name>, switchboard-<name> or sb-<name>"
    }
    for ($parent = [IO.Path]::GetDirectoryName($full); $parent -and $parent.Length -ge $h.Length; $parent = [IO.Path]::GetDirectoryName($parent)) {
        if ((Test-Path -LiteralPath $parent) -and ((Get-Item -LiteralPath $parent -Force -ErrorAction Stop).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            return "$path uses a linked folder"
        }
    }
    if (-not (Test-Path -LiteralPath $full)) { return }
    $item = Get-Item -LiteralPath $full -Force
    if (-not $item.PSIsContainer) { return "$path is a file" }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { return "$path is a link to another folder" }
    if (Test-Path -LiteralPath (Join-Path $full $mark) -PathType Leaf) {
        if ((Get-Item -LiteralPath (Join-Path $full $mark) -Force -ErrorAction Stop).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            return "$path has a linked marker"
        }
        return
    }
    if (@(Get-ChildItem -LiteralPath $full -Force -ErrorAction Stop).Count) {
        return "$path has files in it and no $mark file, so this script may not have made it. If it is an old build folder with nothing else in it, make an empty file with that name there first"
    }
}
$wrong = Test-BuildFolder $root $env:USERPROFILE
if ($wrong) { Fail "$wrong. Nothing was changed." }
# SB_SIGN_STEP (release.py): "build" also keeps the programs it built, "sign" signs and packs exactly those.
$signOnly = $env:SB_SIGN_STEP -eq 'sign'
$programs = 'Switchboard.exe', 'switchboard-install.exe', 'switchboard-node.exe', 'switchboard-hub.exe'
New-Item -ItemType Directory -Force -Path $root | Out-Null
if (-not $signOnly) {
Set-Content -LiteralPath (Join-Path $root $mark) -Value "Switchboard's build scripts made this folder and empty it on every run."
Get-ChildItem -LiteralPath $root -Force | Where-Object { $_.Name -notin 'target', 'dist', $mark } |
    Remove-Item -Recurse -Force
tar -xzf $Tarball -C $root
if ($LASTEXITCODE -ne 0) { Fail 'tar -xzf' }
Remove-Item -LiteralPath $Tarball -Force
}

Set-Location $root
. (Join-Path $root 'scripts\remote\built-list.ps1')
. (Join-Path $root 'scripts\remote\left-certs.ps1')
New-Item -ItemType Directory -Force -Path (Join-Path $root 'target') | Out-Null
$leftCerts = Join-Path $root 'target\left-certs.txt'
Clear-LeftCerts $leftCerts
# The build id the app compares with the download page's latest.json ("Restart to update").
if (-not $env:SB_BUILD) { $env:SB_BUILD = (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmmss') }
$ver = (Select-String -LiteralPath (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$sw = [System.Diagnostics.Stopwatch]::StartNew()
# Any strip on MSVC also drops the .pdb; the exe holds no debug info anyway (Cargo.toml's release profile).
$env:CARGO_PROFILE_RELEASE_STRIP = 'none'
# Keep the remapped target between releases. ThinLTO can link code units in parallel.
$env:CARGO_TARGET_DIR = Join-Path $root 'target'
$env:CARGO_PROFILE_RELEASE_LTO = 'thin'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '8'
# No local folders in the programs (clean-paths.ps1). RUSTFLAGS would switch off the flags in .cargo\config.toml.
. (Join-Path $root 'scripts\remote\clean-paths.ps1')
Remove-Item Env:RUSTFLAGS, Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
$sysroot = (& rustc --print sysroot | Out-String).Trim()
if (-not $sysroot) { Fail 'rustc --print sysroot' }
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$cleanPaths = Join-Path $root 'target\clean-paths.toml'
try { Write-CleanPaths $root $env:USERPROFILE $cargoHome $sysroot $cleanPaths } catch { Fail "clean-paths: $_" }
if ($signOnly) {
    if (-not $env:SB_WIN_SIGN_CERT) { Fail 'SB_SIGN_STEP=sign needs SB_WIN_SIGN_CERT' }
    if (-not (Restore-Built (Join-Path $root 'dist') (Join-Path $root 'target\release') $programs)) {
        Fail 'SB_BUILT_GONE: the files that were built are not here any more, or they changed'
    }
} else {
    # In two calls: in one, cargo would build setup's renderer (sb-scene's gpu feature) into the installer too.
    cargo build --config $cleanPaths --release --locked -q -p sb-node -p sb-hub
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build sb-node sb-hub' }
    tar -xzf "$root-kit.tar.gz" -C $root
    if ($LASTEXITCODE -ne 0) { Fail 'unpack Windows kit' }
    Remove-Item -LiteralPath "$root-kit.tar.gz"
    foreach ($part in 'switchboard-node.exe', 'switchboard-hub.exe') {
        Copy-Item "target\release\$part" 'kit\native\dist' -ErrorAction Stop
    }
    $env:SB_WINDOWS_KIT = Join-Path $root 'target\home.tar.gz'
    tar -czf $env:SB_WINDOWS_KIT -C kit .
    if ($LASTEXITCODE -ne 0) { Fail 'pack Windows kit' }
    cargo build --config $cleanPaths --release --locked -q -p sb-desktop
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build sb-desktop' }
    Remove-Item Env:SB_WINDOWS_KIT
    cargo build --config $cleanPaths --release --locked -q -p sb-install
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build sb-install' }
}
$secs = [int]$sw.Elapsed.TotalSeconds

$exe = Join-Path $root 'target\release\Switchboard.exe'
$inst = Join-Path $root 'target\release\switchboard-install.exe'
foreach ($f in $exe, $inst) { if (-not (Test-Path $f)) { Fail "missing $f" } }

# Resources: load as a data file only (no code runs) and count icon groups and version info.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class SbRes {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr LoadLibraryEx(string file, IntPtr reserved, uint flags);
    [DllImport("kernel32.dll")]
    static extern bool FreeLibrary(IntPtr h);
    delegate bool EnumProc(IntPtr h, IntPtr type, IntPtr name, IntPtr param);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern bool EnumResourceNames(IntPtr h, IntPtr type, EnumProc cb, IntPtr param);
    public static int Count(string path, int type) {
        IntPtr h = LoadLibraryEx(path, IntPtr.Zero, 0x2 | 0x20);
        if (h == IntPtr.Zero) return -1;
        int n = 0;
        EnumResourceNames(h, (IntPtr)type, (a, b, c, d) => { n++; return true; }, IntPtr.Zero);
        FreeLibrary(h);
        return n;
    }
}
'@

# One exe's checks: GUI subsystem, icon, version info with the product name and publisher, GPUI's manifest
# (PerMonitorV2 DPI, asInvoker so Windows never asks for admin), and no Visual C++ runtime DLL imports.
function Check([string]$path, [int]$minIcons) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    # PE subsystem: e_lfanew at 0x3C; Subsystem is at optional header + 68 = e_lfanew + 24 + 68.
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $subsystem = [BitConverter]::ToUInt16($bytes, $pe + 92)
    if ($subsystem -ne 2) { Fail "$path subsystem is $subsystem, want 2 (WINDOWS GUI)" }
    $groups = [SbRes]::Count($path, 14)   # RT_GROUP_ICON
    $icons = [SbRes]::Count($path, 3)     # RT_ICON
    $version = [SbRes]::Count($path, 16)  # RT_VERSION
    $manifest = [SbRes]::Count($path, 24) # RT_MANIFEST
    if ($groups -lt 1 -or $icons -lt $minIcons) { Fail "$path icon resources missing (groups=$groups icons=$icons)" }
    if ($version -lt 1) { Fail "$path has no version info" }
    if ($manifest -lt 1) { Fail "$path has no manifest (no PerMonitorV2 DPI awareness)" }
    $vi = (Get-Item $path).VersionInfo
    if (-not $vi.ProductName -or -not $vi.CompanyName -or -not $vi.FileVersion) {
        Fail "$path version info is missing ProductName, CompanyName or FileVersion"
    }
    # Import names are plain ASCII in the file; a static CRT leaves none of these.
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
    if ($ascii -match '(?i)(vcruntime1\d\d|msvcp1\d\d)(_\d)?\.dll') { Fail "$path needs $($Matches[0]) (the CRT is not static)" }
    return "subsystem=$subsystem icon_groups=$groups icons=$icons manifest=$manifest product='$($vi.ProductName)' company='$($vi.CompanyName)' file_version=$($vi.FileVersion)"
}
$appCheck = Check $exe 7
$instCheck = Check $inst 7

# ---- Signing: runs only when SB_WIN_SIGN_CERT is set ----------------------------------------------------------
# SB_WIN_SIGN_CERT      a .pfx file on this build host
# SB_WIN_SIGN_PASSWORD  its password (optional). signtool only takes one on its command line, where other programs can
#                       read it, so with a password the certificate goes into this account's store while a file is
#                       signed and signtool is told which one to use.
# SB_WIN_SIGN_TIMESTAMP an RFC 3161 timestamp server URL (optional; without one the signature ends with the cert)
# SB_WIN_SIGNTOOL       signtool.exe's path (optional; else the one on the PATH)
# The app and the plain installer are signed before Setup is made from them, then Setup itself.
# Nothing is signed that has a home folder path in it, and with or without signing such a build stops here.
function Sign([string]$path) {
    $n = Measure-HomePaths $path $env:USERPROFILE
    if ($n) { Fail "$(Split-Path -Leaf $path) has $n home folder paths in it, so it was not signed" }
    if (-not $env:SB_WIN_SIGN_CERT) { return }
    $tool = if ($env:SB_WIN_SIGNTOOL) { $env:SB_WIN_SIGNTOOL } else { 'signtool.exe' }
    $a = @('sign', '/fd', 'sha256')
    if ($env:SB_WIN_SIGN_PASSWORD) {
        $pw = ConvertTo-SecureString $env:SB_WIN_SIGN_PASSWORD -AsPlainText -Force
        $had = @(Get-ChildItem Cert:\CurrentUser\My | ForEach-Object { $_.Thumbprint })
        try {
            $pfx = Get-PfxData -FilePath $env:SB_WIN_SIGN_CERT -Password $pw -ErrorAction Stop
            Save-LeftCerts $leftCerts @(@($pfx.EndEntityCertificates) + @($pfx.OtherCertificates) | Where-Object { $_ -and $had -notcontains $_.Thumbprint } | ForEach-Object { $_.Thumbprint })
            $certs = @(Import-PfxCertificate -FilePath $env:SB_WIN_SIGN_CERT -Password $pw -CertStoreLocation Cert:\CurrentUser\My -ErrorAction Stop)
        } catch { $why = $_.Exception.Message; Clear-LeftCerts $leftCerts; Fail "the signing certificate could not be opened: $why" }
        $own = @($certs | Where-Object { $_.HasPrivateKey })[0]
        if (-not $own) { Clear-LeftCerts $leftCerts; Fail 'the signing certificate has no private key' }
        $a += @('/s', 'My', '/sha1', $own.Thumbprint)
    } else { $a += @('/f', $env:SB_WIN_SIGN_CERT) }
    if ($env:SB_WIN_SIGN_TIMESTAMP) { $a += @('/tr', $env:SB_WIN_SIGN_TIMESTAMP, '/td', 'sha256') }
    $code = 1
    try { & $tool @a $path | Out-Null; $code = $LASTEXITCODE } catch { Write-Output "signtool: $($_.Exception.Message)" }
    finally { Clear-LeftCerts $leftCerts }
    if ($code -ne 0) { Fail "signtool could not sign $path" }
    Write-Output "signed: $(Split-Path -Leaf $path)"
}
Sign $exe
Sign $inst
# ---- end of signing ---------------------------------------------------------------------------------------------

New-Item -ItemType Directory -Force -Path (Join-Path $root 'dist') | Out-Null
$notices = Join-Path $root 'packaging\THIRD-PARTY-NOTICES.txt'

# The plain zip, for the in-app updater.
$zip = Join-Path $root 'dist\Switchboard-windows.zip'
if (Test-Path $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -LiteralPath $exe, $notices -DestinationPath $zip -CompressionLevel Optimal
Set-Content -LiteralPath (Join-Path $root 'dist\Switchboard-windows.zip.build') -Value $env:SB_BUILD -NoNewline

# Setup: the installer with the app attached. Piping makes PowerShell wait for a window-subsystem exe.
Get-ChildItem -LiteralPath (Join-Path $root 'dist') -Filter 'Switchboard-Setup-*.exe' | Remove-Item -Force
$setup = Join-Path $root "dist\Switchboard-Setup-$ver.exe"
$made = & $inst --make-setup $setup $exe $notices 2>&1 | Out-String
if ($LASTEXITCODE -ne 0 -or -not (Test-Path $setup)) { Fail "--make-setup: $made" }
Sign $setup
$said = (& $setup --version 2>&1 | Out-String).Trim()
if ($said -notmatch [regex]::Escape($ver)) { Fail "Setup --version said '$said'" }

$exeSize = (Get-Item $exe).Length
$zipSize = (Get-Item $zip).Length
$setupSize = (Get-Item $setup).Length
# switchboard-node for Add a machine, and the hub for a home computer on Windows.
if ($env:SB_SIGN_STEP -eq 'build') {
    if ($env:SB_WIN_SIGN_CERT) { Fail 'SB_SIGN_STEP=build is for unsigned files, and SB_WIN_SIGN_CERT is set' }
    try { Save-Built (Join-Path $root 'target\release') (Join-Path $root 'dist') $programs } catch { Fail "keeping the built files: $_" }
}
foreach ($b in 'switchboard-node', 'switchboard-hub') {
    $built = Join-Path $root "target\release\$b.exe"
    if (-not (Test-Path $built)) { Fail "missing $built" }
    Sign $built
    Copy-Item -LiteralPath $built -Destination (Join-Path $root "dist\$b.exe") -Force
}

# Symbols for reading crash backtraces (docs/building.md), with the exes they match. Only this build's are kept here;
# build-windows.sh copies them. The linker names a .pdb after the crate's binary with dashes as underscores.
$symRoot = Join-Path $root 'dist\symbols'
if (Test-Path $symRoot) { Remove-Item -LiteralPath $symRoot -Recurse -Force }
$sym = Join-Path $symRoot "$ver-$env:SB_BUILD"
New-Item -ItemType Directory -Force -Path $sym | Out-Null
foreach ($b in 'Switchboard', 'switchboard-node', 'switchboard-hub', 'switchboard-install') {
    $pdb = Join-Path $root ("target\release\" + ($b -replace '-', '_') + '.pdb')
    if (-not (Test-Path $pdb)) { Fail "missing $pdb" }
    Copy-Item -LiteralPath $pdb -Destination $sym -Force
    Copy-Item -LiteralPath (Join-Path $root "target\release\$b.exe") -Destination $sym -Force
}
Write-Output "symbols: dist\symbols\$ver-$env:SB_BUILD"
Write-Output "node windows: $((Get-Item (Join-Path $root 'dist\switchboard-node.exe')).Length) bytes"
Write-Output "hub windows: $((Get-Item (Join-Path $root 'dist\switchboard-hub.exe')).Length) bytes"
Write-Output "app: $appCheck"
Write-Output "installer: $instCheck"
Write-Output "setup: $(Split-Path -Leaf $setup) $setupSize bytes ($($made.Trim()))"
Write-Output "windows: v$ver build=${secs}s exe=$exeSize bytes zip=$zipSize bytes"
