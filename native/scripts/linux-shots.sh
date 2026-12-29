#!/usr/bin/env bash
# Linux verification frames: builds the `shots` variant on the Linux host (SB_LINUX_HOST) and runs it on a private Xvfb display with
# lavapipe (software Vulkan), so nothing shows on any screen. Frames come back to <out-dir> on this machine.
#   native/scripts/linux-shots.sh <out-dir> <name>:<SB_SHOT state>:<theme>[:<width>x<height>] ...      one frame per argument
#   native/scripts/linux-shots.sh <out-dir> --all [theme]                           full standard desktop state set
#   SB_DRIVE_FILE=script.txt native/scripts/linux-shots.sh <out-dir> <name>::<theme>  drives the app ($O = frames dir)
# SB_AS_WINDOWS=1 draws the Windows header; SB_AS_MAC=1 puts the Mac's words on the find, join and setup screens; SB_SHOT_SCROLL=<px> scrolls a Settings page down; SB_SHOT_HIST=<row> picks a History row. SB_SIZE=1280x800 takes the frames at another window size. The app reads SWITCHBOARD_URL, else SB_SHOTS_URL from hosts.sh; point it at a
# fake server before driving any action, only GETs may reach the live one.
set -euo pipefail
case "${SB_SHOT_TEXT:-}" in
  ""|100|115|130|150) ;;
  *) echo "Unsupported SB_SHOT_TEXT percentage" >&2; exit 2 ;;
esac
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
sb_hosts SB_LINUX_HOST
H=$SB_LINUX_HOST
REMOTE=${SB_REMOTE:-switchboard-native-shots}
OUT=${1:?out dir}; shift
if [ "$#" -eq 0 ] || [ "${1:-}" = "--all" ]; then
  if [ "${1:-}" = "--all" ]; then shift; fi
  THEME=${1:-light}
  set -- \
    "board::${THEME}" \
    "inspector:inspector:${THEME}" \
    "new:new:${THEME}" \
    "palette:palette:${THEME}" \
    "archive:archive:${THEME}" \
    "plan:plan:${THEME}" \
    "history:history:${THEME}" \
    "changes:changes:${THEME}" \
    "confirm:confirm:${THEME}" \
    "continue:continue:${THEME}" \
    "foryou:foryou:${THEME}" \
    "model:model:${THEME}" \
    "subs-list:subs-list:${THEME}" \
    "switcher:switcher:${THEME}" \
    "quick:quick:${THEME}" \
    "options:more:${THEME}" \
    "new-terminal:addterm:${THEME}" \
    "long-message:msg=@long:${THEME}" \
    "chatpage:chatpage:${THEME}" \
    "job:job:${THEME}" \
    "prep:prep:${THEME}" \
    "activity:activity:${THEME}" \
    "shared:shared:${THEME}" \
    "schedules:schedules:${THEME}" \
    "sent:sent:${THEME}" \
    "limit-switch:limit-switch:${THEME}" \
    "subs:subs:${THEME}" \
    "projects:projects:${THEME}" \
    "offline:offline:${THEME}" \
    "update:update:${THEME}" \
    "update-open:update=open:${THEME}" \
    "agents:agents=pick:${THEME}"
fi
URL=${SWITCHBOARD_URL:-}
[ -n "$URL" ] || { sb_hosts SB_SHOTS_URL; URL=$SB_SHOTS_URL; }
mkdir -p "$OUT"
sb_take_dir "$H" "$REMOTE" SB_REMOTE
rsync -a --delete --exclude "/$SB_DIR_MARK" --exclude target --exclude dist --exclude frames ./ ../branding.toml $H:$REMOTE/
DRIVE=""
if [ -n "${SB_DRIVE_FILE:-}" ]; then
  scp -q "$SB_DRIVE_FILE" $H:$REMOTE/drive.txt
  DRIVE=drive.txt
fi
ssh -q $H "export PATH=\$HOME/.cargo/bin:\$PATH; cd $REMOTE && cargo build --locked -q --profile shots -p sb-desktop --features shots && test -x target/shots/Switchboard"
for spec in "$@"; do
  IFS=: read -r name state theme dimensions <<<"$spec"
  frame_size=${dimensions:-${SB_SIZE:-1440x900}}
  [[ "$frame_size" =~ ^[0-9]+x[0-9]+$ ]] || exit 2
  ssh -q $H "cd $REMOTE && ${SB_AS_WINDOWS:+SB_AS_WINDOWS=1} ${SB_AS_MAC:+SB_AS_MAC=1} ${SB_PERF:+SB_PERF=1} ${SB_SHOT_SCROLL:+SB_SHOT_SCROLL=$SB_SHOT_SCROLL} ${SB_SHOT_HIST:+SB_SHOT_HIST=$SB_SHOT_HIST} ${SB_SHOT_TEXT:+SB_SHOT_TEXT=$SB_SHOT_TEXT} SB_SIZE=$frame_size bash scripts/remote/linux-shot.sh '$name' '$state' '${theme:-light}' '$URL' '$DRIVE'" || true
  rsync -a --include='*.png' --include='*.log' --exclude='*' "$H:$REMOTE/frames/$name/" "$OUT/"
done
