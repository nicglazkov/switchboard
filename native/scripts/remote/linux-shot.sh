#!/usr/bin/env bash
# Runs on the Linux host (from scripts/linux-shots.sh): one shots run on a private Xvfb display with lavapipe.
#   linux-shot.sh <name> <SB_SHOT state> <theme> <server url> [drive file]
# SB_SIZE=1280x800 takes the frame at another window size (default 1440x900). SB_SHOT_SETTINGS='{"inspector_w":340}'
# starts the run with those saved settings (the details panel's width, say). SB_DRIVE holds drive steps when no
# drive file is given; "$O" in either stands for the frames folder.
set -uo pipefail
cd "$(dirname "$0")/../.."
name=$1; state=$2; theme=${3:-light}; url=$4; drive=${5:-}
size=${SB_SIZE:-1440x900}
case "$name" in ""|.*|*/*) echo "linux-shot: '$name' is no name for a frame" >&2; exit 2 ;; esac
O="$PWD/frames/$name"
rm -rf "${O:?}"
mkdir -p "$O"
export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
export SWITCHBOARD_URL="$url" SWITCHBOARD_CACHE="$O/cache" SB_SETTINGS="$O/settings.json"
export SB_SHOT="$state" SB_THEME="$theme" SB_SIZE="$size" SB_SHOT_OUT="$O/$name.png" SB_TIMING=1
# A separate window must be captured by its own handle, not the board behind it.
case "$state" in
  settings=*|accounts|accounts=*|about|agents=*|files)
    if [ -z "$drive" ] && [ -z "${SB_DRIVE:-}" ]; then
      export SB_DRIVE="winshot ${state%%=*} $O/$name.png;quit"
    fi ;;
esac
if [ -n "${SB_SHOT_SETTINGS:-}" ]; then
  printf '%s' "$SB_SHOT_SETTINGS" >"$O/settings.json"
elif [ -n "${SB_SHOT_TEXT:-}" ]; then
  case "$SB_SHOT_TEXT" in
    100|115|130|150) printf '{"ui_text_scale":1.%s}' "${SB_SHOT_TEXT#1}" >"$O/settings.json" ;;
    *) exit 2 ;;
  esac
fi
if [ -n "$drive" ] && [ -f "$drive" ]; then
  SB_DRIVE="$(sed "s#\\\$O#$O#g" "$drive")"
  export SB_DRIVE
elif [ -n "${SB_DRIVE:-}" ]; then
  SB_DRIVE="${SB_DRIVE//\$O/$O}"
  export SB_DRIVE
fi
timeout 180 xvfb-run -a -s "-screen 0 ${size}x24" target/shots/Switchboard >"$O/$name.log" 2>&1
grep -E 'sb-shot|sb-drive unknown|bad key|panic|ERROR' "$O/$name.log" | head -12
