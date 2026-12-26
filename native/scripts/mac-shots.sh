#!/usr/bin/env bash
# Builds the `shots` variant for an Intel Mac (this one) on the Mac build host (SB_MAC_BUILD_HOST, see hosts.sh) and
# brings back a runnable bundle.
#   native/scripts/mac-shots.sh [out-dir]   (default /tmp/sb-shots)
# Then:  native/scripts/mac-shot.sh <out.png> [SB_SHOT state] [dark|light] [WxH]
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
sb_hosts SB_MAC_BUILD_HOST
H=$SB_MAC_BUILD_HOST
REMOTE=${SB_REMOTE:-src/switchboard-native}  # SB_REMOTE: a separate build dir per worktree
OUT=${1:-/tmp/sb-shots}
sb_take_dir "$H" "$REMOTE" SB_REMOTE
rsync -a --delete --exclude "/$SB_DIR_MARK" --exclude target --exclude dist ./ ../branding.toml $H:$REMOTE/
sb_host_opt SB_MAC_EASY || true  # (remote/easy.sh: on unless this is 0)
EASY=1; [ "${SB_MAC_EASY:-1}" != 0 ] || EASY=0
ssh -q $H "SB_MAC_EASY=$EASY MACOSX_DEPLOYMENT_TARGET=11.0 bash -s -- '$REMOTE'" <<'REMOTE'
export PATH="$HOME/.cargo/bin:$PATH"
cd "$1" && . scripts/remote/easy.sh && easy && easy_wait || exit 1
cargo build --locked -q --profile shots -p sb-desktop --features shots --target x86_64-apple-darwin </dev/null 2>&1 | grep -E '^(error|warning: unused)' -A6 | head -60
test -x target/x86_64-apple-darwin/shots/Switchboard
REMOTE
APP="$OUT/SwitchboardShots.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp packaging/macos/Info.plist "$APP/Contents/Info.plist"
cp packaging/macos/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
ID=$(sed -n 's/^id = "\([^"]*\)".*/\1/p' ../branding.toml | head -n 1)  # the bundle id prefix, from branding.toml
plutil -replace CFBundleIdentifier -string "$ID.shots" "$APP/Contents/Info.plist"
plutil -replace CFBundleName -string "Switchboard Shots" "$APP/Contents/Info.plist"
scp -q $H:$REMOTE/target/x86_64-apple-darwin/shots/Switchboard "$APP/Contents/MacOS/Switchboard"
echo "built $APP"
