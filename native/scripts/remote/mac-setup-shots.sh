#!/usr/bin/env bash
# Runs on a Mac (a real one or a hosted one), in a copy of this repository: builds the screenshot variant for this Mac
# and saves a picture of every setup screen. It opens windows, so the Mac must be signed in and its screen on.
#   native/scripts/remote/mac-setup-shots.sh <out-dir> [state ...]     (a state like setup=options or find=join)
# It uses its own settings and an address where nothing answers, so it never reaches a real server.
# SB_SCENE=off shows the still pictures instead. RUNTIME_SHADERS=1 builds without Xcode's Metal Toolchain.
set -euo pipefail
mkdir -p "${1:?out dir}"
out=$(cd "$1" && pwd); shift
cd "$(dirname "$0")/../.."
if [ $# = 0 ]; then
  set -- find=join find=join-typed find=join-busy find=join-done
  for s in intro checking checks laptop blocked confirm running failed options options2 options3 account phone computers \
    chat done; do set -- "$@" "setup=$s"; done
fi
feat=shots; [ -z "${RUNTIME_SHADERS:-}" ] || feat=shots,gpui_platform/runtime_shaders
cargo build --locked --profile shots -p sb-desktop --features "$feat"
bin="${CARGO_TARGET_DIR:-target}/shots/Switchboard"
app="$out/SetupShots.app"; mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp packaging/macos/Info.plist "$app/Contents/Info.plist"
cp packaging/macos/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
plutil -replace CFBundleIdentifier -string com.example.setup-shots "$app/Contents/Info.plist"
cp "$bin" "$app/Contents/MacOS/Switchboard"
missing=0
for state in "$@"; do
  for theme in light dark; do
    name="${state//=/-}-$theme"
    rm -rf "$out/$name.png" "$out/$name-log"
    # 12 s: the picture has come to rest by then.
    open -n -W "$app" --env SB_SHOT="$state" --env SB_THEME="$theme" --env SB_SIZE=1120x760 --env SB_SHOT_DELAY=12000 \
      --env SB_SHOT_OUT="$out/$name.png" --env SB_SETTINGS="$out/state/settings.json" --env SB_LOG=info \
      --env SB_LOG_DIR="$out/$name-log" \
      --env SWITCHBOARD_CACHE="$out/state/cache" --env SWITCHBOARD_URL=http://127.0.0.1:9 \
      --env SB_SCENE="${SB_SCENE:-}" --stderr "$out/$name.log" --stdout "$out/$name.log" || true
    # Why it's a still picture, if it is one.
    grep -hE "setup (picture|scene|shows)|panic|sb-shot could" "$out/$name.log" "$out/$name-log/"* 2>/dev/null || true
    [ -s "$out/$name.png" ] || { echo "no picture of $name"; missing=1; }
  done
done
exit $missing
