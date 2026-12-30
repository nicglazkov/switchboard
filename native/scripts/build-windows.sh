#!/usr/bin/env bash
# Build Switchboard.exe and its installer on the Windows build host (SB_WINDOWS_BUILD_HOST, see hosts.sh; MSVC) and
# bring them back.
#   native/scripts/build-windows.sh
# Output: native/dist/Switchboard-Setup-<version>.exe  (the installer with the app attached: what people download)
#         native/dist/Switchboard-windows.zip  (Switchboard.exe: GUI subsystem, Converge icon; license notices)
#         native/dist/symbols/<version>-<build>/  (.pdb files and their exes, for crash backtraces; not shipped)
# Signing: set SB_WIN_SIGN_CERT (a .pfx path ON the build host) and optionally SB_WIN_SIGN_PASSWORD,
# SB_WIN_SIGN_TIMESTAMP and SB_WIN_SIGNTOOL. Nothing is signed unless SB_WIN_SIGN_CERT is set.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
export -n SB_WIN_SIGN_PASSWORD 2>/dev/null || true  # (only this script needs it, not the programs it runs)
sb_hosts SB_WINDOWS_BUILD_HOST
H=$SB_WINDOWS_BUILD_HOST
# SB_REMOTE: the build folder under the build account's home, so two working copies don't share one.
REMOTE=${SB_REMOTE:-src/switchboard-native}
sb_dir_name "$REMOTE" SB_REMOTE || exit 1  # (windows-build.ps1 looks at the folder itself before it empties it)
sb_update_env
TMP=$(mktemp -d /tmp/sb-win.XXXXXX)
trap 'rm -rf "${TMP:?}"' EXIT

# SB_SIGN_STEP (release.py): "build" brings back a list of the programs it built, and "sign" has exactly those signed
# and packed. No source is sent for it and nothing is built.
STEP=${SB_SIGN_STEP:-}
# Plain files only: no AppleDouble or xattrs in the tarball.
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --exclude ./target --exclude ./dist -czf "$TMP/src.tar.gz" . -C .. branding.toml
if [ "$STEP" != sign ]; then
  SB_UPDATE_PUBKEY="$SB_UPDATE_PUBKEY" bash scripts/server-kit.sh .. "$TMP/kit" "" "" windows
  bash ../scripts/install/fetch-python.sh "$TMP/kit/python" windows-x86_64
  COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -czf "$TMP/kit.tar.gz" -C "$TMP" kit
fi
# The build account's home as scp wants it (C:/Users/<name>); its ssh shell is PowerShell.
W=$(ssh -q $H 'Write-Output $env:USERPROFILE' | tr -d '\r' | tr '\\' /)
[ -n "$W" ] || { echo "build-windows: $H did not say its home folder" >&2; exit 1; }
D=$W/$REMOTE
ssh -q $H "New-Item -ItemType Directory -Force -Path '$(dirname "$D")' | Out-Null"
if [ "$STEP" = sign ]; then scp -q dist/unsigned-windows.sha256 "$H:$D/dist/approved.sha256"
else
  scp -q "$TMP/src.tar.gz" "$H:$D.tar.gz"
  scp -q "$TMP/kit.tar.gz" "$H:$D-kit.tar.gz"
fi
scp -q scripts/remote/windows-build.ps1 "$H:$D-build.ps1"
# ---- Signing: passed on only when set (windows-build.ps1 signs only when SB_WIN_SIGN_CERT is set) ----
# The password goes over ssh's input, in base64 so any character survives, and never on a command line: other programs
# on both computers can read those.
SIGN= Q="'"  # (a ' inside a PowerShell string is written twice)
for v in SB_WIN_SIGN_CERT SB_WIN_SIGN_TIMESTAMP SB_WIN_SIGNTOOL; do
  if [ -n "${!v:-}" ]; then SIGN="$SIGN \$env:$v='${!v//$Q/$Q$Q}';"; fi
done
if [ -n "${SB_WIN_SIGN_PASSWORD:-}" ]; then
  SIGN="$SIGN \$env:SB_WIN_SIGN_PASSWORD=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String((@(\$input) -join '').Trim()));"
fi
# ---- end of signing ----
printf '%s' "${SB_WIN_SIGN_PASSWORD:-}" | base64 | tr -d '\n' | ssh -q $H "\$env:SB_UPDATE_PUBKEY='$SB_UPDATE_PUBKEY'; \$env:SB_UPDATE_FEED='$SB_UPDATE_FEED'; \$env:SB_RELAY_DEFAULT='$SB_RELAY_DEFAULT';${SB_BUILD:+ \$env:SB_BUILD='$SB_BUILD';}${STEP:+ \$env:SB_SIGN_STEP='$STEP';}$SIGN powershell -NoProfile -ExecutionPolicy Bypass -File $D-build.ps1 -Root $D"
mkdir -p dist
[ "$STEP" != build ] || scp -q "$H:$D/dist/unsigned.sha256" dist/unsigned-windows.sha256
rm -f dist/Switchboard-Setup-*.exe
scp -q "$H:$D/dist/Switchboard-Setup-*.exe" dist/
scp -q "$H:$D/dist/Switchboard-windows.zip" dist/Switchboard-windows.zip
rm -f dist/Switchboard-windows.zip.build
scp -q "$H:$D/dist/Switchboard-windows.zip.build" dist/Switchboard-windows.zip.build
scp -q "$H:$D/dist/switchboard-node.exe" dist/switchboard-node.exe
scp -q "$H:$D/dist/switchboard-hub.exe" dist/switchboard-hub.exe
mkdir -p dist/symbols
scp -rq "$H:$D/dist/symbols/*" dist/symbols/
chmod 644 dist/Switchboard-windows.zip dist/switchboard-node.exe dist/switchboard-hub.exe dist/Switchboard-Setup-*.exe
ls -l dist/Switchboard-Setup-*.exe dist/Switchboard-windows.zip
