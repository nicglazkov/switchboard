#!/usr/bin/env bash
# Install the Switchboard server on this computer (macOS or Linux), for the person who runs it. No sudo.
#
#   scripts/install/install-server.sh            # from a copy of the repository or of the server kit
#
# What it puts in place:
#   ~/.local/share/switchboard/app/        the server (server/, agent/sb.py, install/setup.py)
#   ~/.local/share/switchboard/python/     Switchboard's own Python, when the kit carries one for this computer
#   ~/.local/bin/switchboard-hub           the hub: terminals and linked computers (built here, or --hub-binary)
#   ~/.local/share/switchboard/downloads/  what Add a computer hands out (switchboard-node for each OS, sb.py)
#   ~/.local/bin/switchboard               start, stop, status, logs, setup
# and runs three user services: the server (:8130), the hub (:8132) and the downloads (:8131). They are systemd
# user services on Linux and LaunchAgents on macOS; with neither, plain background processes.
#
# Options:
#   --hub-binary PATH   use this switchboard-hub instead of building one
#   --node-dir DIR      a folder with switchboard-node-mac, switchboard-node-linux and switchboard-node.exe
#   --no-hub            skip the hub (no terminals, no linked computers; computers are reached over ssh)
#   --other-ports       when another program has one of the ports 8130, 8131 or 8132, use a free one in its place.
#                       Which ones is kept in ~/.config/switchboard/ports.json, and updates use them too
#   --ports A,B,C       use these ports for the server, the downloads and the hub
#   --no-service        don't start Switchboard when you log in: plain background processes. What an earlier install
#                       set to start with the computer is turned off (--standby does that too). Updates keep it that way
#   --service           start it when you log in again, after --no-service
#   --no-start          install only
#   --standby           install the parts a home computer needs and start nothing, now or when the computer
#                       starts: this computer can then take over as the home computer (on the home computer:
#                       switchboard-node home move <this computer>), or be made one from a backup
#                       (switchboard-node home restore <file>). The same as --no-start --no-service --no-link
#                       --no-setup. Once it is the home computer, run the installer again with --service instead of --standby so
#                       that it also starts with the computer.
#   --no-setup          don't run first-run setup at the end
#   --no-link           don't link this computer to its own server (see below)
#   --no-keys           skip automatic device keys on a fresh home computer
#   --keys              turn keys on, and print a code and a link for the next computer (see below). "Keys only"
#                       stays as it is: this never opens the ports again
#   --set SETTING=on    turn an optional setting on (or =off), again for each one. They're all off on a new install,
#                       and an update leaves them as they are. The names: switchboard setup --options
#   --yes               don't ask anything (setup is skipped unless it was given its own answers)
#   --uninstall         stop and remove everything this put in place (settings and history are kept)
#   --plain             plain output, the same as when it goes to a file or another program
#
# Python: a kit carries Switchboard's own (python/, see fetch-python.sh), and the server, the switchboard command and
# the helper run with it, so the computer needs none. This computer's python3 (3.9 or newer) is used only when the
# kit has none for it, or when the kit's does not run here. With neither, the installer downloads the same pinned
# build itself (fetch-python.sh, checked against python-pins.txt) before it gives up.
#
# The first computer links itself: after the server has started, when the hub is here, this computer has no link
# yet (no ~/.config/switchboard/node.json) and the server has no computers, it takes a code from its own hub and
# sets up the helper and switchboard-node here, so its chats show on the board with nothing to paste. When that
# does not work the install still succeeds, and says the one line to run (switchboard link).
#
# With --keys this computer becomes a home computer that others join with a key: after the link, it runs
# `switchboard keys on` and `switchboard code`, and prints the code and the link. On the next computer that is
# `install-agent.sh --pair <code or link>`, with no address to type. A fresh self-link turns keys on without an offer unless you pass --no-keys.
#
# On a terminal it checks the computer first, shows each step with a spinner and its time, keeps command output in
# ~/.local/share/switchboard/logs/install.log, and ends with the addresses to use. Piped, with --plain, with
# NO_COLOR set or on a dumb terminal, it prints the plain "== <step>" lines (the Mac app reads those).
set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
SHARE="$HOME/.local/share/switchboard"
APP="$SHARE/app"
BIN="$HOME/.local/bin"
CFG="$HOME/.config/switchboard"
DL="$SHARE/downloads/node"
LOGF="$SHARE/logs/install.log"

HUB_BIN="" NODE_DIR="" NO_HUB=0 NO_SERVICE=0 NO_START=0 NO_SETUP=0 NO_LINK=0 YES=0 UNINSTALL=0 PLAIN=0 KEYS=0
STANDBY=0 SETS="" SERVICE=0 OTHER_PORTS=0 PORTS=""
while [ $# -gt 0 ]; do
  case "$1" in
    --hub-binary) HUB_BIN="${2:?--hub-binary needs a path to switchboard-hub}"; shift ;;
    --node-dir) NODE_DIR="${2:?--node-dir needs a folder of switchboard-node builds}"; shift ;;
    --no-hub) NO_HUB=1 ;;
    --other-ports) OTHER_PORTS=1 ;;
    --ports) PORTS="${2:-}"; shift ;;
    --no-service) NO_SERVICE=1 ;;
    --service) SERVICE=1 ;;
    --no-start) NO_START=1 ;;
    --standby) STANDBY=1 NO_START=1 NO_SERVICE=1 NO_LINK=1 NO_SETUP=1 ;;
    --no-setup) NO_SETUP=1 ;;
    --no-link) NO_LINK=1 ;;
    --keys) KEYS=1 ;;
    --no-keys) KEYS=skip ;;
    --set)
      case "${2:-}" in *=on|*=off) SETS="$SETS${SETS:+,}$2" ;;
        *) echo "install-server.sh: --set takes setting=on or setting=off" >&2; exit 2 ;; esac
      shift ;;
    --yes|-y) YES=1 ;;
    --uninstall) UNINSTALL=1 ;;
    --plain) PLAIN=1 ;;
    -h|--help) sed -n '2,/^set -e/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "install-server.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done

if [ -n "$SETS" ] && [ "$NO_START" = 1 ]; then
  echo "install-server.sh: --set needs the server running, so it can't go with --no-start or --standby" >&2; exit 2
fi

# ---------------------------------------------------------------- how it looks
# FANCY: a terminal that can take colors. Everything else gets exactly the plain lines below.
FANCY=0
if [ "$PLAIN" = 0 ] && [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  case "${TERM:-dumb}" in dumb|unknown|"") ;; *) FANCY=1 ;; esac
fi
[ "$PLAIN" = 1 ] && export SWITCHBOARD_PLAIN=1  # setup.py stays plain too

R="" B="" D="" ACC="" GRN="" YEL="" RED=""
UTF=0
case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in *[Uu][Tt][Ff]-8*|*[Uu][Tt][Ff]8*) UTF=1 ;; esac
if [ "$UTF" = 1 ]; then
  G_OK="✓" G_BAD="✗" G_WARN="!" G_INFO="·" G_MARK="◆"
  FRAMES=("⠋" "⠙" "⠹" "⠸" "⠼" "⠴" "⠦" "⠧" "⠇" "⠏")
  BX_TL="╭" BX_TR="╮" BX_BL="╰" BX_BR="╯" BX_H="─" BX_V="│"
else
  G_OK="+" G_BAD="x" G_WARN="!" G_INFO="-" G_MARK="*"
  FRAMES=("|" "/" "-" "\\")
  BX_TL="+" BX_TR="+" BX_BL="+" BX_BR="+" BX_H="-" BX_V="|"
fi

# The updater hands its lock over under any number, 4 too: it moves to 9 before 4 is used (see take_lock).
case "${SWITCHBOARD_LOCK_FD:-}" in
  ''|9|*[!0-9]*) ;;
  *) eval "exec 9>&$SWITCHBOARD_LOCK_FD $SWITCHBOARD_LOCK_FD>&-"; SWITCHBOARD_LOCK_FD=9 ;;
esac
exec 4>&2  # original stderr, so on_exit still prints if a signal hits during a 2>/dev/null command
if [ "$FANCY" = 1 ]; then
  exec 3>&1  # the terminal, while a step's own output goes to the log
  NCOL=$(tput colors 2>/dev/null || true)
  case "$NCOL" in ''|*[!0-9]*) case "$TERM" in *256*|xterm*|screen*|tmux*|rxvt*|linux|vt220|ansi) NCOL=8 ;; *) NCOL=0 ;; esac ;; esac
  if [ "$NCOL" -ge 8 ]; then
    R=$'\033[0m' B=$'\033[1m' D=$'\033[2m'
    case "${COLORTERM:-}" in
      truecolor|24bit) ACC=$'\033[38;2;60;199;194m' GRN=$'\033[38;2;94;201;122m' YEL=$'\033[38;2;232;179;76m' RED=$'\033[38;2;240;98;98m' ;;
      *) if [ "$NCOL" -ge 256 ]; then ACC=$'\033[38;5;80m' GRN=$'\033[38;5;78m' YEL=$'\033[38;5;179m' RED=$'\033[38;5;203m'
         else ACC=$'\033[36m' GRN=$'\033[32m' YEL=$'\033[33m' RED=$'\033[31m'; fi ;;
    esac
  fi
fi

cols() {
  local c; c=$(tput cols 2>/dev/null || true)
  case "$c" in ''|*[!0-9]*|0) c=$(stty size 2>/dev/null </dev/tty | awk '{print $2}' || true) ;; esac
  case "$c" in ''|*[!0-9]*|0) c=${COLUMNS:-80} ;; esac
  echo "$c"
}
WIDTH=$(cols); [ "$WIDTH" -gt 78 ] && WIDTH=78
[ "$WIDTH" -lt 40 ] && WIDTH=40
rep() { local s="" i=0; while [ $i -lt "$2" ]; do s="$s$1"; i=$((i + 1)); done; printf '%s' "$s"; }  # $1 x $2
tilde() { case "$1" in "$HOME"/*) printf '~%s' "${1#"$HOME"}" ;; *) printf '%s' "$1" ;; esac; }

now_ms() {
  if [ -n "${EPOCHREALTIME:-}" ]; then local t=${EPOCHREALTIME/[.,]/}; echo $((10#$t / 1000)); return; fi
  local n; n=$(date +%s%N 2>/dev/null || true)
  case "$n" in *N|''|*[!0-9]*) ;; *) echo $((n / 1000000)); return ;; esac
  perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000' 2>/dev/null && return
  echo $(($(date +%s) * 1000))
}
fmt_ms() {
  local ms=$1
  if [ "$ms" -lt 1000 ]; then printf '%d ms' "$ms"
  elif [ "$ms" -lt 10000 ]; then printf '%d.%ds' $((ms / 1000)) $(((ms % 1000) / 100))
  elif [ "$ms" -lt 60000 ]; then printf '%ds' $((ms / 1000))
  else printf '%dm %02ds' $((ms / 60000)) $(((ms % 60000) / 1000)); fi
}

cursor() {
  if [ "$1" = off ]; then tput civis 2>/dev/null || printf '\033[?25l'; else tput cnorm 2>/dev/null || printf '\033[?25h'; fi
} >&3

SPIN_PID=""
spin_start() {  # $1 = what the step is doing
  local label=$1 t0=$SECONDS max=$((WIDTH - 18))
  [ "${#label}" -gt "$max" ] && label="${label:0:$((max - 3))}..."
  cursor off
  (
    exec 9>&- 4>&-  # (see one_at_a_time)
    trap 'exit 0' TERM
    i=0
    while :; do
      el=$((SECONDS - t0)); ts=""; [ "$el" -ge 2 ] && ts="  $D${el}s$R"
      printf '\r  %s%s%s  %s%-5s%s %s%s\033[K' "$ACC" "${FRAMES[$((i % ${#FRAMES[@]}))]}" "$R" "$D" "$STEP_N/$STEP_TOTAL" "$R" "$label" "$ts" >&3
      i=$((i + 1)); sleep 0.08
    done
  ) &
  SPIN_PID=$!
}
spin_stop() {
  [ -n "$SPIN_PID" ] || return 0
  kill "$SPIN_PID" 2>/dev/null || true
  wait "$SPIN_PID" 2>/dev/null || true
  SPIN_PID=""
  printf '\r\033[K' >&3
  cursor on
}

# A step's result line: glyph, n/N, title, and its time against the right edge.
step_line() {  # $1 = color, $2 = glyph, $3 = title, $4 = time
  local left pad
  left="  $2  $(printf '%-5s' "$STEP_N/$STEP_TOTAL") $3"
  pad=$((WIDTH - ${#left} - ${#4}))
  [ "$pad" -lt 2 ] && pad=2
  printf '  %s%s%s  %s%-5s%s %s%s%s%s\n' "$1" "$2" "$R" "$D" "$STEP_N/$STEP_TOTAL" "$R" "$3" "$(rep ' ' "$pad")" "$D$4" "$R" >&3
}

# Lines shown under a step on a terminal (plain output never shows them).
DETAILS="" WARNED=0
fit() { local t="$*" max=$((WIDTH - 11)); [ "${#t}" -gt "$max" ] && t="${t:0:$((max - 3))}..."; printf '%s' "$t"; }
detail() { [ "$FANCY" = 1 ] && DETAILS="$DETAILS${D}$(fit "$*")${R}"$'\n'; return 0; }
warn() { [ "$FANCY" = 1 ] && { DETAILS="$DETAILS${YEL}$(fit "$*")${R}"$'\n'; WARNED=1; }; return 0; }
show_details() {
  [ -n "$DETAILS" ] || return 0
  printf '%s' "$DETAILS" | while IFS= read -r l; do printf '           %s\n' "$l"; done >&3
  DETAILS=""
}

say() { printf '%s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
CUR="" DIE_MSG="" STEP_N=0 STEP_TOTAL=0 T0=0 LOG_MARK=0

# An update keeps the server and hub it replaces (app.old, switchboard-hub.old) until the new server has answered.
# If anything after the swap fails, they are put back, and started again if this run had stopped them: a failed
# update leaves the server that was working, not the new files with nothing running.
# SWAPPED: 0 nothing to go back to, 1 the new server hasn't answered, 2 it has, and what was kept is being removed.
SWAPPED=0 STOPPED=0 WAS_UP=0 PUT_BACK=0 SAID_BACK=0 PY_NEW=0 WENT_OFF="" BY_HAND_WAS=0 UNIT_BACK=0 IN_PLACE=0 RESTART=0 FINISHED=0
UNDO_DONE=0 UNDO_DID=0 UNDO_LEFT="" DL_SWAP="" FIRST_PORTS="" PORTS_UNDONE=1
# What named the ports before this install moved them (ports_aside), and what the environment said of them.
PORTS_OLD="$SHARE/run/ports-was"
ENV_PORT="${SWITCHBOARD_PORT:-}" ENV_DL_PORT="${SWITCHBOARD_DOWNLOADS_PORT:-}" ENV_HUB_PORT="${SWITCHBOARD_HUB_PORT:-}"
BACK_NOTE="The server that was here before was put back."
BACK_DOWN=""
NOT_BACK_NOTE="The server that was here before could not be put back as a whole. Its files are kept in $(tilde "$SHARE"). Run this again to put it back."

# Ctrl-C, a closed window or lost ssh (HUP) and TERM all end the install the same way, and reach the command that is
# running too. The first one ends it. What then has to be done to the end is done with all three ignored, by the commands
# it runs too (`switchboard start` gives the parts the usual ones back). Not with a trap that starts over: in the bash of
# a Mac (3.2), Ctrl-C that ends a command in a loop ends the script there. A closed window or a pipe nobody reads also
# makes printing fail, so nothing that has to be done may hang on that.
ENDING=0
caught() {  # $1 = the exit code for it
  [ "$ENDING" = 0 ] || return 0
  ENDING=1
  exit "$1"
}
to_the_end() { ENDING=1; trap '' HUP INT TERM; "$@"; }

put_back() {
  [ "$SWAPPED" = 1 ] || return 0
  to_the_end put_back_all
  SWAPPED=0 PUT_BACK=2
  if is_back; then PUT_BACK=1; fi
}
is_back() {
  local f
  [ ! -e "$SHARE/app.old" ] && [ -f "$APP/server/server.py" ] && [ ! -e "$SHARE/python.old" ] || return 1
  [ ! -e "$BIN/switchboard-hub.old" ] && [ ! -e "$HUB_UNIT.old" ] && [ ! -e "$PORTS_OLD" ] || return 1
  for f in $WENT_OFF; do [ -f "$SVC_DIR/$f" ] || return 1; done
}
# A folder's .old goes back in its place. Each move looks first at what is there: mv puts a folder inside one that exists.
folder_back() {  # $1 = the folder
  if [ -d "$1.old" ]; then
    if [ -e "$1" ]; then
      rm -rf "$1.bad"
      [ -e "$1.bad" ] || mv "$1" "$1.bad"
    fi
    [ -e "$1" ] || mv "$1.old" "$1"
  fi
  [ -e "$1.old" ] || [ ! -e "$1" ] || rm -rf "$1.bad"
}
# The user manager may be offline, or an interrupted uninstall may have removed the unit.
remove_start_link() {
  local file="$HOME/.config/systemd/user/$1.service" link
  link="${file%/*}/default.target.wants/$1.service"
  [ -L "$link" ] || return 0
  case "$(readlink "$link")" in
    "$file"|"../$1.service") rm -f "$link" ;;
  esac
}

# Stops a service whose file was taken away before, and it no longer starts with the computer. (The link by hand too:
# systemctl may not turn off what has no file any more.)
unit_off() {
  systemctl --user stop "$1" >/dev/null 2>&1 || true
  systemctl --user disable --now "$1" >/dev/null 2>&1 || true
  remove_start_link "$1"
}

# An install that moves the ports writes them in ports.json, in env and in the service files. All of those are kept until
# the new server has answered, on the disk, so that the next install can go back after one that was killed.
ports_aside() {
  local f
  [ "$SWAPPED" = 1 ] || return 0
  rm -rf "${PORTS_OLD:?}" "$PORTS_OLD.new"
  mkdir -p "$PORTS_OLD.new" && printf '%s\n' "$PORTS_FILE" >"$PORTS_OLD.new/ports" || return 1
  [ ! -f "$SHARE/env" ] || cp -p "$SHARE/env" "$PORTS_OLD.new/env" || return 1
  for f in $SVC_FILES; do [ ! -f "$SVC_DIR/$f" ] || cp -p "$SVC_DIR/$f" "$PORTS_OLD.new/$f" || return 1; done
  mv "$PORTS_OLD.new" "$PORTS_OLD"
}
ports_back() {
  local f py="${PY:-}" ok=1
  [ -d "$PORTS_OLD" ] || return 0
  # (before this install has looked for a Python: the one the old server runs with)
  [ -x "$py" ] || py="$SHARE/python/bin/python3"
  [ -x "$py" ] || py=$(command -v python3)
  "$py" -B "$REPO/server/ports.py" save "$(cat "$PORTS_OLD/ports")" || ok=0
  if [ ! -f "$PORTS_OLD/env" ]; then rm -f "$SHARE/env"
  else cp -p "$PORTS_OLD/env" "$SHARE/env.new" && mv -f "$SHARE/env.new" "$SHARE/env" || ok=0; fi
  for f in $SVC_FILES; do
    rm -f "$SVC_DIR/$f.new"
    if [ -f "$PORTS_OLD/$f" ]; then cp -p "$PORTS_OLD/$f" "$SVC_DIR/$f.back" && mv -f "$SVC_DIR/$f.back" "$SVC_DIR/$f" || ok=0
    elif [ -f "$SVC_DIR/$f" ]; then  # (this install made it, and it has the new ports)
      if [ "$OSN" = mac ]; then launchctl bootout "gui/$(id -u)/${f%.plist}"; else unit_off "${f%.service}"; fi
      rm -f "$SVC_DIR/$f"
    fi
  done
  [ "$OSN" = mac ] || systemctl --user daemon-reload
  [ "$ok" = 0 ] || rm -rf "${PORTS_OLD:?}"
}
put_back_all() {
  {
    [ "$STOPPED" = 1 ] && "$BIN/switchboard" stop
    # (as it was: the environment comes before ports.json for all that is started here)
    [ -z "$ENV_PORT" ] || export SWITCHBOARD_PORT="$ENV_PORT"
    [ -z "$ENV_DL_PORT" ] || export SWITCHBOARD_DOWNLOADS_PORT="$ENV_DL_PORT"
    [ -z "$ENV_HUB_PORT" ] || export SWITCHBOARD_HUB_PORT="$ENV_HUB_PORT"
    [ -f "$BIN/switchboard-hub.old" ] && mv -f "$BIN/switchboard-hub.old" "$BIN/switchboard-hub"
    if [ -f "$HUB_UNIT.old" ]; then UNIT_BACK=1; mv -f "$HUB_UNIT.old" "$HUB_UNIT"; fi
    [ "$UNIT_BACK" = 0 ] || [ "$MODE" != systemd ] || { systemctl --user daemon-reload; systemctl --user enable switchboard-hub; }
    # The Python the old server ran with goes back too. With none kept, the new one stays: the services name it.
    folder_back "$SHARE/python"
    [ ! -e "$SHARE/python.old" ] && [ ! -e "$BIN/switchboard-hub.old" ] && [ ! -e "$HUB_UNIT.old" ] || return 0
    for f in $WENT_OFF; do  # (the service files --no-service took away: see services_off)
      [ -f "$SVC_DIR/$f" ] || mv -f "$SVC_OFF/$f" "$SVC_DIR/$f"  # (it may not have got to that one)
      [ "$OSN" = mac ] || { systemctl --user daemon-reload; systemctl --user enable "${f%.service}"; }
    done
    ports_back  # (after the service files are back in their places, with the Python that is back)
    if [ "$BY_HAND_WAS" = 1 ]; then : >"$BY_HAND"; else rm -f "$BY_HAND"; fi
    # Last, because app.old says that this isn't finished: a run killed before it is put right by selfupdate.py.
    [ ! -e "$PORTS_OLD" ] || return 0
    folder_back "$APP"
    [ ! -e "$APP.old" ] || return 0
  } >/dev/null 2>&1 || true
  BACK_DOWN=""
  # (--standby and --no-start start nothing new, but a server that was running runs again; check each part #565)
  if [ "$STOPPED" = 1 ] && { [ "$NO_START" = 0 ] || [ "$WAS_UP" = 1 ]; }; then
    local back_out="" back_rc=0 b_ok=0
    back_out=$(start_parts 2>&1) || back_rc=$?
    BACK_DOWN=$(printf '%s\n' "$back_out" | sed -n \
      -e 's/^switchboard: could not start [^ .]*\.switchboard\.\([a-z]*\).*/\1/p' \
      -e 's/^switchboard: could not start switchboard-\([a-z]*\).*/\1/p' \
      -e 's/^switchboard: could not start switchboard\(:.*\)\{0,1\}$/server/p' | sort -u | tr '\n' ' ' | sed 's/ $//')
    if [ -z "$BACK_DOWN" ] && [ "$back_rc" != 0 ]; then
      BACK_DOWN=$("$BIN/switchboard" status 2>/dev/null | sed -n 's/^  \([a-z]*\) .* not answering$/\1/p' | tr '\n' ' ' | sed 's/ $//')
      [ -n "$BACK_DOWN" ] || BACK_DOWN="some parts"
    fi
    if [ -z "$BACK_DOWN" ] && [ "$MODE" = plain ]; then
      for _ in 1 2 3 4 5; do
        if answers; then b_ok=1; break; fi
        sleep 0.5
      done
      [ "$b_ok" = 1 ] || BACK_DOWN="server"
    fi
  fi
}
# Only the rollback names recognized by server/leftovers.py SET_ASIDE.
remove_set_aside() {
  local d
  for d in "${SHARE:?}"/{app,python}.bad*; do
    [[ "${d##*/}" =~ ^(app|python)\.bad(-[0-9]+)?$ ]] || continue
    rm -rf "$d" || return 1
  done
  return 0
}
# The only place where app.old is deleted: the new server has answered, or none was to be started.
keep_new() {
  IN_PLACE=1
  [ "$SWAPPED" = 0 ] || SWAPPED=2
  rm -rf "${PORTS_OLD:?}" "$PORTS_OLD.new"  # (first: without it an old server that goes back stays on the new ports as a whole)
  # app.old goes in one move, so there is never half a server to go back to
  if [ -d "$SHARE/app.old" ]; then rm -rf "$SHARE/app.gone"; [ -e "$SHARE/app.gone" ] || mv "$SHARE/app.old" "$SHARE/app.gone" || true; fi
  rm -rf "$SHARE/app.gone" "$SHARE/app.old" "$BIN/switchboard-hub.old" "$HUB_UNIT.old" "$SHARE/python.old"
  remove_set_aside
  SWAPPED=0
}
is_our_ctl() { [ -f "$1" ] && [ ! -L "$1" ] && head -n 5 "$1" 2>/dev/null | grep -q 'Switchboard server on this machine'; }
undo_rm() {
  local p="$1"
  [ -e "$p" ] || [ -L "$p" ] || return 0
  UNDO_DID=1
  rm -rf "$p" 2>/dev/null || true
  if [ -e "$p" ] || [ -L "$p" ]; then
    UNDO_LEFT="$UNDO_LEFT${UNDO_LEFT:+$'\n'}$(tilde "$p")"
  fi
}
# Stopped during a first install (#623): stop and remove only what this run put in place.
# Anything that was already here (settings, data, keys, node.json, a non-Switchboard file) stays untouched.
undo_first_install() {
  local f svc_gone=0
  UNDO_DONE=1
  IN_PLACE=0
  if [ "$STOPPED" = 1 ] && [ -x "$BIN/switchboard" ] && is_our_ctl "$BIN/switchboard"; then
    "$BIN/switchboard" stop >/dev/null 2>&1 || true
  fi
  for f in $SVC_FILES; do
    case " $SVC_STAGE_WAS " in *" $f "*) ;; *) rm -f "$SVC_DIR/$f.new" 2>/dev/null || true ;; esac
    case " ${SVC_WAS:-} " in *" $f "*) continue ;; esac
    [ -e "$SVC_DIR/$f" ] || [ -L "$SVC_DIR/$f" ] || continue
    UNDO_DID=1
    if [ "$OSN" = mac ]; then
      launchctl bootout "gui/$(id -u)/${f%.plist}" >/dev/null 2>&1 || true
    else
      unit_off "${f%.service}" >/dev/null 2>&1 || true
      svc_gone=1
    fi
    rm -f "$SVC_DIR/$f" 2>/dev/null || true
    if [ -e "$SVC_DIR/$f" ] || [ -L "$SVC_DIR/$f" ]; then
      UNDO_LEFT="$UNDO_LEFT${UNDO_LEFT:+$'\n'}$(tilde "$SVC_DIR/$f")"
    fi
  done
  [ "$svc_gone" = 0 ] || systemctl --user daemon-reload >/dev/null 2>&1 || true
  if [ "${NODE_WAS:-1}" = 0 ] && [ -x "$BIN/switchboard-node" ] && node_hub_is_here; then
    UNDO_DID=1
    "$BIN/switchboard-node" uninstall >/dev/null 2>&1 || true
  fi
  # Even without an old app there can be saved origins, download links and a local node.
  if [ -n "$FIRST_PORTS" ] && ! ports_py save "$FIRST_PORTS"; then
    PORTS_UNDONE=0
  fi
  for f in "${UNDO_STAGING[@]}"; do
    undo_rm "$f"
  done
  undo_rm "$APP"
  [ "${PY_WAS:-1}" = 1 ] || undo_rm "$SHARE/python"
  [ "${DL_WAS:-1}" = 1 ] || undo_rm "$SHARE/downloads"
  for f in $WENT_OFF; do
    if [ -f "$SVC_OFF/$f" ] && ! mv -f "$SVC_OFF/$f" "$SVC_DIR/$f"; then
      RUN_WAS=1
      UNDO_LEFT="$UNDO_LEFT${UNDO_LEFT:+$'\n'}$(tilde "$SVC_OFF/$f")"
    fi
  done
  [ "${RUN_WAS:-1}" = 1 ] || undo_rm "$SHARE/run"
  [ "${ENV_WAS:-1}" = 1 ] || undo_rm "$SHARE/env"
  [ "${BY_HAND_WAS:-1}" = 1 ] || undo_rm "$BY_HAND"
  [ -z "$FIRST_PORTS" ] || [ "$PORTS_UNDONE" = 0 ] || [ "${PORTS_JSON_WAS:-1}" = 1 ] || undo_rm "$PORTS_PATH"
  [ "${BIN_HUB_WAS:-1}" = 1 ] || undo_rm "$BIN/switchboard-hub"
  if [ "$CTL_ASIDE" = 1 ] && { [ -e "$BIN/switchboard-before" ] || [ -L "$BIN/switchboard-before" ]; }; then
    UNDO_DID=1
    mv -f "$BIN/switchboard-before" "$BIN/switchboard" 2>/dev/null || \
      UNDO_LEFT="$UNDO_LEFT${UNDO_LEFT:+$'\n'}$(tilde "$BIN/switchboard")"
  elif [ "${BIN_SB_WAS:-1}" = 0 ] && { [ -e "$BIN/switchboard" ] || [ -L "$BIN/switchboard" ]; }; then
    if is_our_ctl "$BIN/switchboard"; then
      undo_rm "$BIN/switchboard"
    else
      UNDO_DID=1
      UNDO_LEFT="$UNDO_LEFT${UNDO_LEFT:+$'\n'}$(tilde "$BIN/switchboard") (not Switchboard's, left as it is)"
    fi
  fi
  if [ "$OSN" = mac ] && [ "${LA_LOGS_WAS:-1}" = 0 ]; then
    undo_rm "$HOME/Library/Logs/Switchboard"
  fi
  [ "$UNDO_DID" = 0 ] || [ "${CACHE_WAS:-1}" = 1 ] || clean_apple_pycache >/dev/null 2>&1 || true
  if [ "${LOGS_WAS:-1}" = 0 ] && [ "$FANCY" = 0 ]; then
    rm -rf "$SHARE/logs" 2>/dev/null || true
  fi
  if [ "${LOCK_HELD:-0}" = 1 ]; then
    [ "${LOCK_WAS:-1}" = 1 ] || rm -f "$SHARE/install.lock" 2>/dev/null || true
    [ "${SHARE_WAS:-1}" = 1 ] || rmdir "$SHARE" 2>/dev/null || true
    exec 9>&- 2>/dev/null || true
  fi
  [ "${BIN_WAS:-1}" = 1 ] || rmdir "$BIN" 2>/dev/null || true
  [ "${CFG_WAS:-1}" = 1 ] || rmdir "$CFG" 2>/dev/null || true
}
# Starts the parts. launchd refuses one that was told to stop and isn't gone yet, for longer than `start` waits.
start_parts() {
  local said rc=0
  if [ "$OSN" != mac ]; then "$BIN/switchboard" start 9>&- 4>&-; return; fi
  said=$("$BIN/switchboard" start 2>&1 9>&- 4>&-) || rc=$?
  case "$said" in
    *"could not start"*)
      rc=0
      said=$("$BIN/switchboard" start --missing 2>&1 9>&- 4>&-) || rc=$?
      [ -z "$said" ] || printf '%s\n' "$said" >&2
      return "$rc" ;;
    *)
      [ -z "$said" ] || printf '%s\n' "$said" >&2
      return "$rc" ;;
  esac
}
start_again() { start_parts >/dev/null 2>&1 || true; }
# What this computer has now, for an install that didn't get to its end ("" when nothing was swapped).
now_here() {
  [ "$SAID_BACK" = 0 ] || return 0
  if [ "$PUT_BACK" = 1 ]; then
    if [ -n "$BACK_DOWN" ]; then
      local list; list=$(printf '%s' "$BACK_DOWN" | sed 's/ /, /g')
      printf 'The server that was here before was put back, but did not start: %s. Run: switchboard start --missing' "$list"
    else
      printf '%s' "$BACK_NOTE"
    fi
  elif [ "$PUT_BACK" = 2 ]; then printf '%s' "$NOT_BACK_NOTE"
  elif [ "$UNDO_DONE" = 1 ]; then
    if [ "$PORTS_UNDONE" = 0 ]; then
      printf 'Could not restore the saved addresses. Check %s before installing again. ' "$(tilde "$PORTS_PATH")"
    fi
    if [ -n "$UNDO_LEFT" ]; then
      local list; list=$(printf '%s' "$UNDO_LEFT" | tr '\n' ',' | sed 's/,/, /g')
      if [ -x "$BIN/switchboard" ] && is_our_ctl "$BIN/switchboard"; then
        printf 'Some files could not be removed: %s. To remove them, run: ~/.local/bin/switchboard uninstall' "$list"
      else
        printf 'Some files could not be removed: %s. Remove them yourself (for example with rm -rf).' "$list"
      fi
    elif [ "$UNDO_DID" = 1 ] && [ "$PORTS_UNDONE" = 1 ]; then
      printf 'What this install put in place was removed.'
    fi
  elif [ "$IN_PLACE" = 0 ]; then :
  elif [ "$NO_START" = 1 ]; then printf 'The new version is in place.'
  else printf 'The new server is in place and runs.'; fi
}

die() {
  put_back
  local note; note=$(now_here)
  [ -z "$note" ] || { SAID_BACK=1; set -- "$* $note"; }
  if [ "$FANCY" = 1 ]; then
    DIE_MSG="$*"
    [ -n "$CUR" ] || printf '\n  %s%s%s  %s\n\n' "$RED" "$G_BAD" "$R" "$*" >&2
    exit 1
  fi
  printf 'install-server.sh: %s\n' "$*" >&2; exit 1
}

# Run one step. Plain: the "== title" line and its output. Terminal: a spinner while its output goes to the log,
# then a check mark (or a cross, with the step's last lines and where the log is).
run_step() {  # $1 = plain title, $2 = title on a terminal, $3 = what the spinner says, $4 = the function
  if [ "$FANCY" = 0 ]; then step "$1"; "$4"; return; fi
  STEP_N=$((STEP_N + 1)); CUR="$3"; DETAILS=""; WARNED=0
  printf '\n== %s\n' "$1" >>"$LOGF"
  LOG_MARK=$(wc -l <"$LOGF" | tr -d ' ')
  T0=$(now_ms)
  spin_start "$3"
  "$4" >>"$LOGF" 2>&1
  local el; el=$(fmt_ms $(($(now_ms) - T0)))
  spin_stop
  if [ "$WARNED" = 1 ]; then step_line "$YEL" "$G_WARN" "$2" "$el"; else step_line "$GRN" "$G_OK" "$2" "$el"; fi
  show_details
  CUR=""
}

on_exit() {  # $1 = the exit code
  local rc=$1 note=""
  set +e  # (printing may fail)
  if [ -n "${DL_SWAP:-}" ] && [ ! -e "$DL_SWAP" ] && [ -d "$DL_SWAP.old" ]; then
    mv "$DL_SWAP.old" "$DL_SWAP"
  fi
  if [ "$FINISHED" = 0 ]; then
    if [ "$UNINSTALL" = 0 ] && [ "${HERE_BEFORE:-1}" = 0 ] && { [ "$rc" = 129 ] || [ "$rc" = 130 ] || [ "$rc" = 143 ]; }; then
      to_the_end undo_first_install
    else
      if [ "$SWAPPED" = 1 ]; then put_back; [ "$rc" != 0 ] || rc=1
      elif [ "$SWAPPED" = 2 ]; then to_the_end keep_new; fi
      [ "$RESTART" = 0 ] || to_the_end start_again
    fi
    [ "$rc" = 0 ] || note=$(now_here)
  fi
  [ "$PY_NEW" = 0 ] || rm -rf "$SHARE/python.new"
  [ -z "${PY_TMP:-}" ] || rm -rf "$PY_TMP"
  if [ "$FINISHED" = 0 ] && [ "$UNDO_DONE" = 0 ] && [ "$rc" != 0 ] && [ "${HERE_BEFORE:-1}" = 0 ] && [ ! -d "$APP" ] && [ ! -d "$SHARE/app.old" ]; then
    if [ "${LOCK_HELD:-0}" = 1 ]; then
      [ "${LOCK_WAS:-1}" = 1 ] || rm -f "$SHARE/install.lock" 2>/dev/null || true
      [ "${SHARE_WAS:-1}" = 1 ] || rmdir "$SHARE" 2>/dev/null || true
      exec 9>&- 2>/dev/null || true
    fi
  fi
  if [ "$FANCY" = 0 ]; then
    # (a step that stopped by itself, not through die, which says this in its own line)
    [ -z "$note" ] || printf 'install-server.sh: stopped before it finished. %s\n' "$note" >&4
    exit "$rc"
  fi
  spin_stop
  if [ -n "$CUR" ]; then
    local el; el=$(fmt_ms $(($(now_ms) - T0)))
    step_line "$RED" "$G_BAD" "$(fit "$CUR")" "$el"
    [ -n "$DIE_MSG" ] && printf '           %s\n' "$DIE_MSG" >&3
    [ -z "$note" ] || printf '           %s\n' "$note" >&3
    case "$rc" in 129|130|143) printf '           Stopped.\n' >&3; LOG_MARK="" ;; esac
    if [ -n "$LOG_MARK" ] && [ -s "$LOGF" ] && [ "$(wc -l <"$LOGF" | tr -d ' ')" -gt "$LOG_MARK" ]; then
      printf '\n           %sLast lines of its output:%s\n' "$D" "$R" >&3
      tail -n +"$((LOG_MARK + 1))" "$LOGF" | grep -v '^$' | tail -n 12 | cut -c 1-$((WIDTH - 13)) |
        while IFS= read -r l; do printf '           %s%s %s%s\n' "$D" "$BX_V" "$l" "$R"; done >&3
    fi
    printf '\n           Full log: %s\n\n' "$(tilde "$LOGF")" >&3
  elif [ -n "$note" ]; then
    printf '\n  %s%s%s  Stopped before it finished. %s\n\n' "$RED" "$G_BAD" "$R" "$note" >&3
  fi
  exit "$rc"
}
trap 'RC=$? ENDING=1; on_exit "$RC"' EXIT
trap 'caught 129' HUP
trap 'caught 130' INT
trap 'caught 143' TERM
trap : PIPE  # (a print that fails is an error like any other; what this starts gets the usual one)

# Whether they were there before: a first install that stops takes away only what it made itself (#623).
SHARE_WAS=0; [ -d "$SHARE" ] && SHARE_WAS=1
LOCK_WAS=0; [ -e "$SHARE/install.lock" ] && LOCK_WAS=1
LOCK_HELD=0  # (1 once this script has the lock: nobody else's is removed)
lock_same_inode() {  # true when open fd 9 is still the live file at $1 (a lock on a deleted file never counts, #557)
  if command -v perl >/dev/null 2>&1; then
    perl -e 'my @a = stat(STDIN); my @b = stat($ARGV[0]); exit((@a && @b && $a[0] == $b[0] && $a[1] == $b[1]) ? 0 : 1)' "$1" <&9 2>/dev/null
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os, sys; a = os.fstat(0); b = os.stat(sys.argv[1]); sys.exit(0 if (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino) else 1)' "$1" <&9 2>/dev/null
  else
    [ /dev/fd/9 -ef "$1" ]
  fi
}

# One install or uninstall at a time, by hand or by an update (selfupdate.py, which takes this lock first and hands it
# over here). Held by file 9, so the system frees it when this script is gone, however it ended. What it starts and
# leaves running must not keep it: that gets 9>&-. After locking we check that fd 9 is still the file on disk (#557).
take_lock() {
  local rc=0 why="" fd="${SWITCHBOARD_LOCK_FD:-}" tries=0
  unset SWITCHBOARD_LOCK_FD
  while [ "$tries" -lt 5 ]; do
    tries=$((tries + 1))
    rc=0; why=""
    case "$fd" in
      9) ;;
      ''|*[!0-9]*) if ! { mkdir -p "$SHARE" && : >>"$SHARE/install.lock"; } 2>/dev/null; then
          die "could not write in $(tilde "$SHARE"), so nothing was changed. Check that the disk isn't full and that the folder is yours."
        fi
        exec 9>>"$SHARE/install.lock" ;;
    esac
    # Only contention returns 1.
    if command -v flock >/dev/null; then why=$(flock -n 9 2>&1) || rc=$?
    else why=$(perl -MErrno=EWOULDBLOCK -e 'open(F, ">&=9") && flock(F, 6) and exit 0; exit 1 if $! == EWOULDBLOCK; print "$!"; exit 2' 2>&1) || rc=$?; fi
    [ "$rc" != 1 ] || die "An update is already running on this computer. If it never ends, restart the home computer."
    if [ "$rc" != 0 ]; then
      # (A computer that can't lock files at all still gets its server, without the record that setup's undo needs.)
      say "This computer could not lock a file (${why:-error $rc}). Don't start another install or update until this one ends."
      return 0
    fi
    if lock_same_inode "$SHARE/install.lock"; then
      LOCK_HELD=1
      return 0
    fi
    exec 9>&-
    fd=""
  done
  die "An update is already running on this computer. If it never ends, restart the home computer."
}

one_at_a_time() {
  # An install that was killed left the old server in app.old. It goes back first: nobody knows if the new one works.
  [ -d "$SHARE/app.old" ] || [ -d "$PORTS_OLD" ] || return 0
  # It is started too, so that it runs if this install ends before it has stopped anything itself.
  [ "$NO_START" = 1 ] || STOPPED=1
  SWAPPED=1
  # (Stopped here, the install ends, and on_exit does all of it. In a shell of its own: bash 3.2 would otherwise still
  # have its output turned off when it says so.)
  ( put_back_all ) || true
  SWAPPED=0
  STOPPED=0 UNIT_BACK=0
  [ ! -e "$PORTS_OLD" ] || die "Could not restore the previous ports. Check storage and run the installer again."
  [ ! -e "$APP.old" ] || die "$NOT_BACK_NOTE"
}

VERSION=""
if [ -f "$REPO/VERSION" ]; then VERSION=$(head -n 1 "$REPO/VERSION")
elif [ -f "$REPO/native/Cargo.toml" ]; then VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$REPO/native/Cargo.toml" | head -n 1); fi

header() {  # $1 = what this run does
  local right="${VERSION:+$VERSION}" left="Switchboard" pad
  pad=$((WIDTH - 2 - 2 - ${#left} - 2 - ${#1} - ${#right}))
  [ "$pad" -lt 2 ] && pad=2
  printf '\n  %s%s%s %s%s%s  %s%s%s%s\n' "$ACC" "$G_MARK" "$R" "$B" "$left" "$R" "$1" "$(rep ' ' "$pad")" "$D$right" "$R" >&3
  printf '  %s%s%s\n' "$D" "$(rep "$BX_H" $((WIDTH - 2)))" "$R" >&3
}
section() { printf '\n  %s%s%s\n\n' "$B" "$*" "$R" >&3; }

OS=$(uname -s)
case "$OS" in
  Linux) OSN=linux ;;
  Darwin) OSN=mac ;;
  *) die "this script is for macOS and Linux. On Windows, run scripts\\install\\install-server.ps1 in PowerShell." ;;
esac

has_systemd() { [ "$OSN" = linux ] && command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1; }
# Someone who turned starting at login off keeps it off through updates, which run this with no flags for it.
[ "$UNINSTALL" = 1 ] || take_lock
BY_HAND="$SHARE/no-service"
if [ "$SERVICE" = 1 ] && [ "$NO_SERVICE" = 1 ]; then
  die "choose either --service or --no-service."
fi
if [ "$UNINSTALL" = 0 ] && [ "$SERVICE" = 0 ] && [ "$NO_SERVICE" = 0 ] && [ ! -e "$APP" ] && [ ! -e "$SHARE/app.old" ] && [ ! -e "$BY_HAND" ]; then
  NO_SERVICE=1
  if [ "$YES" = 0 ] && [ "$NO_SETUP" = 0 ] && [ -t 0 ]; then
    printf 'Start the server at login so other devices can reach it? [y/N] '
    read -r answer || answer=''
    case "$answer" in y|Y|yes|Yes|YES) NO_SERVICE=0 ;; esac
  fi
fi
if [ "$SERVICE" = 1 ]; then NO_SERVICE=0; elif [ -f "$BY_HAND" ]; then NO_SERVICE=1; fi
[ -f "$BY_HAND" ] && BY_HAND_WAS=1
# What starts the server with the computer, and where --no-service and --standby put it (gone with run/ on uninstall).
SVC_OFF="$SHARE/run/services-off"
if [ "$OSN" = mac ]; then
  SVC_DIR="$HOME/Library/LaunchAgents" SVC_FILES="com.switchboard.server.plist com.switchboard.hub.plist com.switchboard.downloads.plist"
else
  SVC_DIR="$HOME/.config/systemd/user" SVC_FILES="switchboard.service switchboard-hub.service switchboard-downloads.service"
fi
MODE=plain
if [ "$NO_SERVICE" = 0 ]; then
  if [ "$OSN" = mac ]; then MODE=launchd; elif has_systemd; then MODE=systemd; fi
fi
HUB_UNIT="$HOME/.config/systemd/user/switchboard-hub.service"
[ "$OSN" != mac ] || HUB_UNIT="$HOME/Library/LaunchAgents/com.switchboard.hub.plist"

# Never arm undo before taking the complete snapshot.
receipt_tool=${SB_DESKTOP_RECEIPT:-}
if [ "${SB_DESKTOP_RECEIPT_VERSION:-}" != 4 ] || [ ! -f "$receipt_tool" ] || [ ! -x "$receipt_tool" ]; then
  receipt_tool=
fi
unset SB_DESKTOP_RECEIPT SB_DESKTOP_RECEIPT_VERSION
seal_receipt=0
CTL_ASIDE=0
# Snapshot what existed before a first install changes anything (#623).
HERE_BEFORE=1
BIN_WAS=0; [ -d "$BIN" ] && BIN_WAS=1
BIN_SB_WAS=0; { [ -e "$BIN/switchboard" ] || [ -L "$BIN/switchboard" ]; } && BIN_SB_WAS=1
BIN_HUB_WAS=0; { [ -e "$BIN/switchboard-hub" ] || [ -L "$BIN/switchboard-hub" ]; } && BIN_HUB_WAS=1
PY_WAS=0; { [ -e "$SHARE/python" ] || [ -L "$SHARE/python" ]; } && PY_WAS=1
ENV_WAS=0; { [ -e "$SHARE/env" ] || [ -L "$SHARE/env" ]; } && ENV_WAS=1
DL_WAS=0; { [ -e "$SHARE/downloads" ] || [ -L "$SHARE/downloads" ]; } && DL_WAS=1
RUN_WAS=0; { [ -e "$SHARE/run" ] || [ -L "$SHARE/run" ]; } && RUN_WAS=1
LOGS_WAS=0; { [ -e "$SHARE/logs" ] || [ -L "$SHARE/logs" ]; } && LOGS_WAS=1
LA_LOGS_WAS=0; { [ -e "$HOME/Library/Logs/Switchboard" ] || [ -L "$HOME/Library/Logs/Switchboard" ]; } && LA_LOGS_WAS=1
CFG_WAS=0; [ -d "$CFG" ] && CFG_WAS=1
PORTS_PATH="${SWITCHBOARD_CONFIG_DIR:-$CFG}/ports.json"
PORTS_JSON_WAS=0; { [ -e "$PORTS_PATH" ] || [ -L "$PORTS_PATH" ]; } && PORTS_JSON_WAS=1
# Only a first self-link can enable keys automatically. Keep existing choices.
NEW_KEYS=0
if [ "$KEYS" = 0 ] && [ -z "${SWITCHBOARD_CONFIG_DIR:-}${SWITCHBOARD_NODE_CONFIG:-}" ] &&
   [ -f "$REPO/server/keys.py" ] && [ ! -e "$CFG/server.json" ] && [ ! -L "$CFG/server.json" ] &&
   [ ! -e "$CFG/server.json.bak" ] && [ ! -e "$CFG/node.json" ] && [ ! -e "$CFG/device.key" ]; then
  NEW_KEYS=1
fi
CACHE_WAS=0; { [ -e "$HOME/Library/Caches/com.apple.python" ] || [ -L "$HOME/Library/Caches/com.apple.python" ]; } && CACHE_WAS=1
NODE_WAS=0
for _f in "${SWITCHBOARD_NODE_CONFIG:-$CFG/node.json}" "$BIN/switchboard-node"; do
  if [ -e "$_f" ] || [ -L "$_f" ]; then NODE_WAS=1; fi
done
SVC_WAS="" SVC_STAGE_WAS=""
for _f in $SVC_FILES; do
  if [ -e "$SVC_DIR/$_f.new" ] || [ -L "$SVC_DIR/$_f.new" ]; then SVC_STAGE_WAS="$SVC_STAGE_WAS $_f"; fi
  if [ -e "$SVC_DIR/$_f" ] || [ -L "$SVC_DIR/$_f" ]; then SVC_WAS="$SVC_WAS $_f"; fi
done

if [ "$UNINSTALL" = 0 ]; then
  if [ -L "$SHARE/env.new" ] || [ "$SHARE/env.new" -ef "$SHARE/env" ] ||
     { [ -e "$SHARE/env.new" ] && [ ! -f "$SHARE/env.new" ]; }; then
    die "Move $(tilde "$SHARE/env.new") somewhere safe before installing."
  fi
  if [ ! -e "$APP" ] && [ ! -L "$APP" ] && [ ! -d "$SHARE/app.old" ]; then
    # Outside our private tree these names may belong to another program.
    for _f in "$BIN/switchboard.new" "$BIN/switchboard-hub.new" "$BIN/switchboard-hub.old"; do
      if [ -e "$_f" ] || [ -L "$_f" ]; then die "Move $(tilde "$_f") somewhere safe before installing."; fi
    done
    UNDO_STAGING=("$BIN/switchboard.new" "$BIN/switchboard-hub.new")
    for _f in "$SHARE/app.new" "$SHARE/python.new" "$SHARE/env.new" "$DL.new" "$SHARE/downloads/python.new" "$SHARE/downloads/python.tmp"; do
      if [ ! -e "$_f" ] && [ ! -L "$_f" ]; then UNDO_STAGING+=("$_f"); fi
    done
    HERE_BEFORE=0
    if [ "$LOCK_HELD" = 1 ] && [ -n "$receipt_tool" ] && [ "$BIN_SB_WAS$BIN_HUB_WAS$ENV_WAS$DL_WAS" = 0000 ] &&
       [ ! -e "$CFG/server.json" ] && [ ! -e "$CFG/server.json.bak" ] && [ ! -e "$CFG/fleet.json" ]; then
      if first_home=$("$receipt_tool" --setup-check) && [ "$first_home" = SB_FIRST_HOME ]; then seal_receipt=1; fi
    fi
  fi
  one_at_a_time
  for live in "$DL" "$SHARE/downloads/python"; do
    if [ ! -e "$live" ] && [ ! -L "$live" ] && [ -d "$live.old" ]; then
      mv "$live.old" "$live" || die "Could not restore $(tilde "$live")."
    fi
  done
fi

if [ "$FANCY" = 1 ]; then
  mkdir -p "$(dirname "$LOGF")"
  : >"$LOGF"
fi

# ---------------------------------------------------------------- uninstall
# A switchboard-node on this machine was not put here by this installer: it is what links a computer to a server,
# and that server may be another one. It goes with the server only when node.json says its hub is this machine.
node_hub_is_here() {  # unsure counts as no
  local cfg="${SWITCHBOARD_NODE_CONFIG:-$CFG/node.json}" hub host mine
  [ -f "$cfg" ] || return 1
  hub=$(sed -n 's/.*"hub"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$cfg" | head -n 1)
  host=${hub#*://}; host=${host%%/*}
  case "$host" in
    \[*) host=${host#\[}; host=${host%%\]*} ;;  # [fd7a::1]:8132
    *:*:*) ;;                                   # a bare IPv6 address
    *) host=${host%:*} ;;
  esac
  host=$(printf '%s' "$host" | tr 'A-Z' 'a-z')
  [ -n "$host" ] || return 1
  case "$host" in localhost|127.*|::1) return 0 ;; esac
  # this machine's own names and addresses, as it gives them itself (nothing is looked up)
  for mine in $({ hostname; hostname -s; hostname -I; ifconfig | awk '$1 == "inet" || $1 == "inet6" { print $2 }'
                  ip -o addr | awk '{ print $4 }'; } 2>/dev/null | tr 'A-Z' 'a-z'); do
    [ "${mine%%[/%]*}" = "$host" ] && return 0
  done
  return 1
}
NODE_GONE=0 NODE_SAID=""
node_part() {
  [ -x "$BIN/switchboard-node" ] || return 0
  if node_hub_is_here; then
    if NODE_SAID=$("$BIN/switchboard-node" uninstall 2>&1); then NODE_GONE=1; else NODE_GONE=2; fi
  else
    NODE_GONE=3
  fi
}
node_lines() {  # what became of the node, one line each
  case "$NODE_GONE" in
    1) printf '%s\n' "This computer was linked to its own server with switchboard-node, which was removed too:"
       printf '%s\n' "$NODE_SAID" | sed 's/^/  /' ;;
    2) printf '%s\n' "This computer is linked to its own server with switchboard-node, which could not remove itself:"
       printf '%s\n' "$NODE_SAID" | sed 's/^/  /'
       printf '%s\n' "It is still installed. Update it and run: switchboard-node uninstall" ;;
    3) printf '%s\n' "This computer is still linked to a Switchboard server as one of its computers: switchboard-node"
       printf '%s\n' "was left as it is. To remove that too, run: switchboard-node uninstall" ;;
  esac
}
# What this leaves, from the same list as `switchboard uninstall` (server/leftovers.py), one line each. It only
# looks. Read before anything is removed, while Switchboard's own Python is still here to read it with.
STAYS=""
stays() {
  local py="$SHARE/python/bin/python3" tool="$REPO/server/leftovers.py" out node=""
  [ ! -x "$BIN/switchboard-node" ] || node=--node  # (what becomes of its own files is said with it)
  [ -x "$py" ] || py=$(command -v python3 || true)
  [ -f "$tool" ] || tool="$APP/server/leftovers.py"
  if [ -n "$py" ] && out=$("$py" "$tool" sweep --server-only $node --os "$OSN" 2>/dev/null) && [ "${out##*$'\n'}" = ok ]; then
    STAYS=$(printf '%s\n' "$out" | sed -n "s/^left$(printf '\t')//p")
  else
    STAYS="$(tilde "$CFG")  settings and keys"$'\n'"$(tilde "$SHARE")  history and logs"$'\n'"Not every place could be checked: that needs Python 3."
  fi
  if [ -d "$SHARE/python" ] && [ -f "$HOME/.claude/switchboard/sb.py" ]; then
    STAYS="$STAYS${STAYS:+$'\n'}$(tilde "$SHARE/python")  Switchboard's own Python, which the helper still uses"
  fi
}
# The Linux desktop app was once saved under the name of the switchboard command. It is a compiled program that holds
# its own name for downloads; the command is a script.
is_app() { [ -f "$1" ] && [ "$(head -c 2 "$1" | tr -d '\0')" != '#!' ] && LC_ALL=C grep -aq 'SwitchboardDesktop/' "$1"; }
is_program() { [ -f "$1" ] && [ "$(head -c 4 "$1" | tr -d '\0')" = $'\177ELF' ]; }
# Such an app goes to its own name (as it does by itself, sb-core linuxname.rs), before the command takes this one.
app_aside() {
  local old="$BIN/switchboard" new="$BIN/switchboard-app" menu="$HOME/.local/share/applications/switchboard.desktop"
  local was="$old|switchboard"
  [ "$OSN" = linux ] || return 0
  # (a disk that takes capitals and small letters for the same: the app may be called Switchboard, and is this file)
  if [ "$BIN/Switchboard" -ef "$old" ]; then was="$BIN/[Ss]witchboard|[Ss]witchboard"; fi
  if ! is_app "$old"; then  # another program (an app from before October 12 cannot be told from one) is never lost
    is_program "$old" || return 0
    new="$BIN/switchboard-before"
    if [ -e "$new" ] || [ -L "$new" ]; then
      die "a program is at $(tilde "$old"), where the switchboard command goes, and $(tilde "$new") is taken. Move one of them, then run this again."
    fi
    CTL_ASIDE=1
    mv "$old" "$new"
    say "A program that was at $(tilde "$old") is now $(tilde "$new")"
  elif is_app "$new"; then
    rm -f "$old"
  elif [ -e "$new" ] || [ -L "$new" ]; then
    die "the desktop app is at $(tilde "$old"), where the switchboard command goes, and $(tilde "$new") is taken. Move one of them, then run this again."
  else
    if [ -L "$old" ]; then ln -s "$(readlink -f "$old")" "$new" && rm -f "$old"  # (it is kept somewhere else, and stays there)
    else mv "$old" "$new"; fi
    say "The desktop app is now $(tilde "$new")"
  fi
  ! is_app "$old.old" || rm -f "$old.old"  # (the copy an update of the app kept: going back would land on the command)
  [ -f "$menu" ] || return 0
  if sed -E "s#^Exec=($was)([[:space:]]|\$)#Exec=$new\2#" "$menu" > "$menu.new"; then
    cat "$menu.new" > "$menu"
  fi
  rm -f "$menu.new"
}
uninstall() {
  stays
  local ctl="$BIN/switchboard"
  if ! is_our_ctl "$ctl"; then ctl=""; fi  # (the app, its link or another program: not this server's to run or remove)
  [ -n "$ctl" ] && [ -x "$ctl" ] && "$BIN/switchboard" stop >/dev/null 2>&1 || true
  drop_services
  rm -f "$SHARE/no-service"
  node_part
  # Switchboard's own Python goes too, unless the helper for Claude Code is still here and runs with it.
  [ -f "$HOME/.claude/switchboard/sb.py" ] || rm -rf "$SHARE/python" "$SHARE/python.old"
  rm -rf "$APP" "$SHARE/app.old" "$SHARE/downloads" "$SHARE/run" "$SHARE/update" "$SHARE/env" "$SHARE/env.new" "$SHARE/uninstall" "$BIN/switchboard-hub" "$BIN/switchboard-hub.old" ${ctl:+"$ctl"}
  # (what an update that was killed can leave)
  remove_set_aside
  rm -rf "$SHARE/downloads.new" "$SHARE/downloads.old" "$SHARE/app.new" "$SHARE/app.gone" "$SHARE/python.new" "$BIN/switchboard-hub.new" "$BIN/switchboard-hub.old.new" "$BIN/switchboard.new"
  clean_apple_pycache
  rm -f "$SHARE/install.lock"
  exec 9>&-
}
clean_apple_pycache() {  # #680: remove only Switchboard's subfolders in Apple's Python cache
  local base="$HOME/Library/Caches/com.apple.python" h real sub d
  [ -d "$base" ] || return 0
  real=$(cd "$HOME" 2>/dev/null && pwd -P || printf '%s' "$HOME")
  for h in "$HOME" "$real"; do
    for sub in ".local/share/switchboard" ".claude/switchboard"; do
      d="$base$h/$sub"
      [ -e "$d" ] || continue
      rm -rf "$d"
      d="${d%/*}"
      while [ "$d" != "$base" ] && [ "${d#"$base"/}" != "$d" ]; do
        rmdir "$d" 2>/dev/null || break
        d="${d%/*}"
      done
    done
  done
  rmdir "$base" 2>/dev/null || true
}
# Takes away what starts the parts at login. Only the files in this home folder: with none here there's nothing to do.
drop_services() {
  local p u
  for p in server hub downloads; do
    rm -f "$HOME/Library/LaunchAgents/com.switchboard.$p.plist".{old,new}  # (left by an install that was killed)
    [ -f "$HOME/Library/LaunchAgents/com.switchboard.$p.plist" ] || continue
    launchctl bootout "gui/$(id -u)/com.switchboard.$p" 2>/dev/null || true
    rm -f "$HOME/Library/LaunchAgents/com.switchboard.$p.plist"
  done
  for u in switchboard switchboard-hub switchboard-downloads; do
    rm -f "$HOME/.config/systemd/user/$u.service".{old,new}
    remove_start_link "$u"
    [ -f "$HOME/.config/systemd/user/$u.service" ] || continue
    systemctl --user disable --now "$u" >/dev/null 2>&1 || true
    rm -f "$HOME/.config/systemd/user/$u.service"
    systemctl --user daemon-reload >/dev/null 2>&1 || true
  done
}

if [ "$UNINSTALL" = 1 ]; then
  take_lock
  if [ "$FANCY" = 0 ]; then
    uninstall
    say "Switchboard is removed from this computer."
    if [ -n "$STAYS" ]; then
      say "Left on this computer:"
      printf '%s\n' "$STAYS" | sed 's/^/  /'
      say "Settings and history are kept in case you install it again."
    fi
    node_lines
    exit 0
  fi
  header "removing the server"
  STEP_TOTAL=1
  printf '\n' >&3
  run_step "Removing Switchboard" "Removed the server, hub, downloads and services" "Stopping and removing Switchboard" uninstall
  if [ -n "$STAYS" ]; then
    printf '\n  Left on this computer. Settings and history are kept in case you install it again:\n' >&3
    printf '%s\n\n' "$STAYS" | sed 's/^./    &/' >&3
  fi
  [ "$NODE_GONE" = 0 ] || { node_lines | sed 's/^/  /'; printf '\n'; } >&3
  exit 0
fi

[ -f "$REPO/server/server.py" ] && [ -f "$REPO/agent/sb.py" ] || die "run this from a full copy of the Switchboard repository (no server/ or agent/ next to it)."

# ---------------------------------------------------------------- what this machine has
# Switchboard's own Python first: the one the kit carries for this kind of computer, as an archive (python/
# python-<kind>.tar.gz with its line in python/SHA256SUMS) or laid out already (python/<kind>/, what the Mac app
# carries so its programs can be signed). It is unpacked beside the place it will have (python.new), tried, and
# moved into place with the server (s_server). One that is here already and is the same build is kept as it is.
case "$(uname -m)" in arm64|aarch64) ARCH=arm64 ;; x86_64|amd64) ARCH=x86_64 ;; *) ARCH="" ;; esac
# (a shell started under Rosetta says x86_64 on an Apple silicon Mac)
[ "$OSN" = mac ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] && ARCH=arm64
KIND="$OSN-$ARCH"
PY_OWN="$SHARE/python"
PY_FROM=""   # own: Switchboard's own Python; system: this computer's
PY_NOTE=""   # why the kit's Python is not used, when it has one
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d ' ' -f 1; else shasum -a 256 "$1" | cut -d ' ' -f 1; fi; }
py_runs() { "$1" -c 'import sys, ssl, hashlib, http.server; sys.exit(0 if sys.version_info >= (3, 9) else 1)' >/dev/null 2>&1; }
own_python() {  # $1 = the folder it is in (the kit's python/)
  local arc="$1/python-$KIND.tar.gz" tree="$1/$KIND" pin="" got
  [ -n "$ARCH" ] || return 1
  if [ -f "$arc" ]; then
    pin=$(awk -v n="python-$KIND.tar.gz" '$2 == n || $2 == "*"n { print $1; exit }' "$1/SHA256SUMS" 2>/dev/null || true)
    [ -n "$pin" ] || { PY_NOTE="the kit's Python has no line in its SHA256SUMS"; return 1; }
  elif [ -x "$tree/bin/python3" ]; then
    pin=$(cat "$tree/.pin" 2>/dev/null || true)
    [ -n "$pin" ] || pin="tree"
  else
    return 1
  fi
  if [ -x "$PY_OWN/bin/python3" ] && [ "$(cat "$PY_OWN/.pin" 2>/dev/null || true)" = "$pin" ] && py_runs "$PY_OWN/bin/python3"; then
    PY="$PY_OWN/bin/python3"; return 0
  fi
  rm -rf "$PY_OWN.new"
  mkdir -p "$PY_OWN.new"
  PY_NEW=1
  if [ -f "$arc" ]; then
    got=$(sha "$arc")
    [ "$got" = "$pin" ] || { rm -rf "$PY_OWN.new"; PY_NEW=0; die "the kit's Python (python-$KIND.tar.gz) does not match its SHA-256. Nothing was installed."; }
    tar -xzf "$arc" -C "$PY_OWN.new" --strip-components 1 2>/dev/null || { rm -rf "$PY_OWN.new"; PY_NEW=0; PY_NOTE="the kit's Python did not unpack"; return 1; }
  else
    cp -R "$tree/." "$PY_OWN.new/" || { rm -rf "$PY_OWN.new"; PY_NEW=0; PY_NOTE="the kit's Python could not be copied"; return 1; }
  fi
  printf '%s\n' "$pin" > "$PY_OWN.new/.pin"
  if ! py_runs "$PY_OWN.new/bin/python3"; then
    rm -rf "$PY_OWN.new"; PY_NEW=0
    PY_NOTE="Switchboard's own Python does not run on this computer"
    return 1
  fi
  PY="$PY_OWN.new/bin/python3"
}
PY=""
if own_python "$REPO/python"; then PY_FROM=own
else
  # None in the kit (a copy of the repository): one an earlier install put here is still the one to use.
  if [ -z "$PY_NOTE" ] && [ -x "$PY_OWN/bin/python3" ] && py_runs "$PY_OWN/bin/python3"; then PY="$PY_OWN/bin/python3"; PY_FROM=own
  else PY=$(command -v python3 || true); PY_FROM=system; fi
fi
# No Python that can run the server anywhere on this computer: download the pinned build now, rather than send the
# person off to install one. (Not when the kit's own did not run here: the same build would not either.)
PY_TMP=""
if [ "$PY_FROM" = system ] && [ -z "$PY_NOTE" ] && [ -n "$ARCH" ] && [ -f "$HERE/fetch-python.sh" ] && [ -f "$HERE/python-pins.txt" ] \
   && { [ -z "$PY" ] || ! py_runs "$PY"; }; then
  PY_TMP=$(mktemp -d "${TMPDIR:-/tmp}/switchboard-python.XXXXXX")
  if bash "$HERE/fetch-python.sh" "$PY_TMP" "$KIND" >/dev/null 2>&1 && own_python "$PY_TMP"; then PY_FROM=own
  else PY_NOTE="Switchboard's own Python could not be downloaded"; fi
  # (the archive stays until the downloads are made: the computers added to this server get it from there)
fi
py_missing() {
  [ -z "$PY_NOTE" ] || say "(${PY_NOTE}, so this computer's own Python is needed.)"
  say "Python 3 is not installed. Switchboard's server is a Python program (3.9 or newer, nothing else to add)."
  case "$OSN" in
    mac) say "Install it with:  xcode-select --install   (or from https://www.python.org/downloads/)" ;;
    linux) if command -v apt-get >/dev/null; then say "Install it with:  sudo apt-get install -y python3"
           elif command -v dnf >/dev/null; then say "Install it with:  sudo dnf install -y python3"
           elif command -v pacman >/dev/null; then say "Install it with:  sudo pacman -S python"
           else say "Install python3 with your package manager."; fi ;;
  esac
  say "Then run this script again."
}
py_ok() { "$PY" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)'; }
py_ver() { "$PY" -c 'import platform; print(platform.python_version())'; }

# The user's own time zone: the weekly usage days are counted in it.
TZNAME=""
if [ -n "${TZ:-}" ]; then TZNAME="$TZ"
elif [ -L /etc/localtime ]; then TZNAME=$(readlink /etc/localtime | sed 's#.*/zoneinfo/##')
elif [ -f /etc/timezone ]; then TZNAME=$(cat /etc/timezone)
fi
case "$TZNAME" in */*|UTC) ;; *) TZNAME=UTC ;; esac

# Where the hub comes from: given (--hub-binary), dist (a ready-made one next to the repo), build (Rust), none.
CARGO=$(command -v cargo || { [ -x "$HOME/.cargo/bin/cargo" ] && echo "$HOME/.cargo/bin/cargo"; } || true)
[ -f "$REPO/native/Cargo.toml" ] || CARGO=""  # a server kit has no Rust sources to build from
HUB_SRC=none
if [ "$NO_HUB" = 0 ]; then
  if [ -n "$HUB_BIN" ]; then HUB_SRC=given
  elif [ -x "$REPO/native/dist/switchboard-hub-$OSN" ]; then HUB_SRC=dist
  elif [ -n "$CARGO" ]; then HUB_SRC=build; fi
fi

# ---------------------------------------------------------------- the ports
# server/ports.py knows them: from the environment, else from ports.json, else the usual ones. It also says which
# program has one that is taken. That program is never stopped.
ports_py() { "$PY" -B "$REPO/server/ports.py" "$@"; }
# PORTS_WAS is what the Switchboard that is here uses, and PORTS_FILE what is kept for it, without the environment.
PORTS_WAS="" PORTS_FILE="" TAKEN=""
ports_look() {  # sets PORTS, and TAKEN: a line for each that another program has
  local skip="" p
  PORTS_WAS=$(ports_py get | tr ' ' ',')
  PORTS_FILE=$(env -u SWITCHBOARD_PORT -u SWITCHBOARD_DOWNLOADS_PORT -u SWITCHBOARD_HUB_PORT "$PY" -B "$REPO/server/ports.py" get | tr ' ' ',')
  if [ -n "$PORTS" ]; then
    ports_py check "$PORTS" 2>/dev/null || die "--ports takes three different ports from 1024 to 65535 (not 8136 or 8137), like 8140,8141,8142"
  else
    PORTS="$PORTS_WAS"
    # (ports in the environment that the file can't keep stay there alone, as before)
    ports_py check "$PORTS" 2>/dev/null || PORTS_FILE="$PORTS"
  fi
  # (no hub: nothing opens its port)
  if [ "$HUB_SRC" = none ] && { [ "$NO_HUB" = 1 ] || [ ! -x "$BIN/switchboard-hub" ]; }; then skip="--skip=${PORTS##*,}"; fi
  if [ "$HERE_BEFORE" = 1 ] && [ "$OTHER_PORTS" = 1 ]; then PORTS=$(ports_py pick "$PORTS" --ours $skip | tr ' ' ','); fi
  if [ "$HERE_BEFORE" = 1 ]; then  # what the Switchboard that is here listens on is its own
    for p in ${PORTS_WAS//,/ }; do skip="$skip --skip=$p"; done
  fi
  # shellcheck disable=SC2086
  TAKEN=$(ports_py taken "$PORTS" $skip) || die "the ports could not be checked."
  if [ -n "$TAKEN" ] && [ "$OTHER_PORTS" = 1 ] && [ "$HERE_BEFORE" = 0 ]; then ports_other; fi
  ports_set
}
ports_other() {
  local skip=""
  if [ "$HUB_SRC" = none ]; then skip="--skip=${PORTS##*,}"; fi
  # shellcheck disable=SC2086
  PORTS=$(ports_py pick "$PORTS" $skip | tr ' ' ',') || die "no free port was found."
  [ -n "$PORTS" ] || die "no free port was found."
  ports_set
}
ports_set() {
  IFS=, read -r PORT DL_PORT HUB_PORT <<<"$PORTS"
  # (what the switchboard command and the server read comes from the environment first)
  [ -z "${SWITCHBOARD_PORT:-}" ] || export SWITCHBOARD_PORT="$PORT"
  [ -z "${SWITCHBOARD_DOWNLOADS_PORT:-}" ] || export SWITCHBOARD_DOWNLOADS_PORT="$DL_PORT"
  [ -z "${SWITCHBOARD_HUB_PORT:-}" ] || export SWITCHBOARD_HUB_PORT="$HUB_PORT"
}
ports_said() { printf '%s\n' "$TAKEN" | cut -f 2-; }
ports_words() { printf '%s, %s and %s' "$PORT" "$DL_PORT" "$HUB_PORT"; }
# Another program has a port and nobody said to use another. With nothing to start now, saying so is enough.
ports_stop() {
  [ "$NO_START" = 0 ] || return 0
  die "$(ports_said | tr '\n' ' ')Nothing was installed. To use other ports, run this again with --other-ports."
}
ports_can_ask() { [ "$YES" = 0 ] && [ -t 0 ]; }
ports_ask() {
  local a
  printf '\n  Use other ports for Switchboard? [Y/n] '
  read -r a || a=n
  case "$a" in ""|y|Y|yes|Yes) ports_other; printf '  Switchboard will use ports %s.\n' "$(ports_words)" ;; *) ports_stop ;; esac
}
# After the server has answered: what becomes of the devices paired with a key. An update leaves the switchboard-node
# that is here as it is, and one from before ports.json doesn't find the server any more.
ports_devices() {
  local mode old
  mode=$("$PY" "$APP/server/keys.py" mode 2>/dev/null) || return 0
  [ "$mode" != off ] || return 0
  old=$("$PY" "$APP/server/keys.py" old 2>/dev/null) || true
  if [ -n "$old" ]; then  # (`switchboard status`, just before this, printed all of it)
    warn "switchboard-node on this computer is too old for these ports"
    warn "To see the line that replaces it: switchboard status"
  elif [ "$HERE_BEFORE" = 1 ] && [ "$PORTS" != "$PORTS_WAS" ]; then
    say "Devices paired with a key go on as they are."
  fi
}
ports_keep() {
  [ "$PORTS" != "$PORTS_FILE" ] || grep -q '"moving_from"' "${SWITCHBOARD_CONFIG_DIR:-$CFG}/ports.json" 2>/dev/null || return 0
  ports_aside || die "could not write in $(tilde "$SHARE/run")."
  [ "$HERE_BEFORE" = 1 ] || FIRST_PORTS="$PORTS_FILE"
  ports_py save "$PORTS" || die "could not write $(tilde "$PORTS_PATH")."
  # A hub that was told where to listen (hub_listen) stays at that address, on the new port.
  if grep -q '^export SWITCHBOARD_HUB_LISTEN=' "$SHARE/env" 2>/dev/null; then
    sed "s/^\(export SWITCHBOARD_HUB_LISTEN=.*\):[0-9]*/\1:$HUB_PORT/" "$SHARE/env" > "$SHARE/env.new"
    mv -f "$SHARE/env.new" "$SHARE/env"
  fi
  say "Ports $(ports_words), for the server, the downloads and the hub"
  if [ "$HERE_BEFORE" = 1 ] && [ "$PORTS" != "$PORTS_WAS" ]; then
    say "The ports changed."
    if [ "$PORT" != "${PORTS_WAS%%,*}" ]; then
      say "If you entered an address in the app, open Settings, Server. Keep the same home address and change the port to $PORT."
      warn "In Settings, Server, change the port on saved home addresses to $PORT"
    fi
    if [ "$NO_HUB" = 0 ] && [ "$HUB_PORT" != "${PORTS_WAS##*,}" ]; then
      say "For computers linked by address, open Add a computer and use a new code and command for hub port $HUB_PORT."
      warn "Use Add a computer to link computers by address again on hub port $HUB_PORT"
    fi
  fi
}

if [ "$FANCY" = 0 ]; then
  step "Checking this machine"
  if [ -z "$PY" ]; then py_missing; exit 1; fi
  py_ok || die "Python $(py_ver) is too old. Switchboard needs 3.9 or newer."
  if [ "$PY_FROM" = own ]; then say "Python $(py_ver), Switchboard's own"
  else
    [ -z "$PY_NOTE" ] || say "(${PY_NOTE}, so this computer's own is used.)"
    say "Python $(py_ver) at $PY"
  fi
  if command -v ssh >/dev/null; then say "ssh is here (for computers added over ssh)"; else say "No ssh client: computers can still link with a code, but not be added over ssh."; fi
  say "Time zone $TZNAME"
  ports_look
  if [ -n "$TAKEN" ]; then
    if [ "$OTHER_PORTS" = 1 ]; then ports_said; say "Using ports $(ports_words) instead."
    elif ports_can_ask; then ports_said; ports_ask
    elif [ "$NO_START" = 1 ]; then ports_said
    else ports_stop; fi
  fi
else
  header "server installer"
  section "Checking this computer"
  NOTES=""
  note() {  # a line under the table; a line that starts with a glyph starts a new note
    case "$*" in *"$G_WARN$R  "*|*"$G_INFO$R  "*) [ -n "$NOTES" ] && NOTES="$NOTES"$'\n' ;; esac
    NOTES="$NOTES$*"$'\n'
  }
  row() {  # $1 = ok|warn|bad|info, $2 = label, $3 = what was found
    local c g
    case "$1" in ok) c=$GRN g=$G_OK ;; warn) c=$YEL g=$G_WARN ;; bad) c=$RED g=$G_BAD ;; *) c=$D g=$G_INFO ;; esac
    if [ "$1" = ok ] || [ "$1" = info ]; then
      printf '  %s%s%s  %-14s%s%s%s\n' "$c" "$g" "$R" "$2" "$D" "$3" "$R" >&3
    else
      printf '  %s%s%s  %-14s%s\n' "$c" "$g" "$R" "$2" "$3" >&3
    fi
  }

  # System
  if [ "$OSN" = mac ]; then sysname="macOS $(sw_vers -productVersion 2>/dev/null || true)"
  elif [ -r /etc/os-release ]; then sysname=$(. /etc/os-release && echo "${PRETTY_NAME:-${NAME:-Linux}}")
  else sysname="Linux $(uname -r)"; fi
  row ok "System" "$sysname, $(uname -m)"

  # Python
  if [ -z "$PY" ]; then
    row bad "Python" "not installed (3.9 or newer is needed)"
    printf '\n' >&3
    py_missing | fold -s -w $((WIDTH - 4)) | sed 's/^/  /' >&3
    printf '\n' >&3
    exit 1
  fi
  if ! py_ok; then row bad "Python" "$(py_ver) is too old"; die "Python $(py_ver) is too old. Switchboard needs 3.9 or newer."; fi
  if [ "$PY_FROM" = own ]; then row ok "Python" "$(py_ver), Switchboard's own"
  elif [ -n "$PY_NOTE" ]; then
    row warn "Python" "$(py_ver), this computer's own"
    note "${YEL}${G_WARN}${R}  ${PY_NOTE}, so this computer's"
    note "   own Python is used instead."
  else row ok "Python" "$(py_ver)"; fi

  # Ports
  ports_look
  if [ -n "$TAKEN" ]; then
    row warn "Ports" "$(printf '%s\n' "$TAKEN" | cut -f 1 | tr '\n' ' ' | sed 's/ $//; s/ /, /g') in use"
    while IFS= read -r l; do note "${YEL}${G_WARN}${R}  $l"; done <<<"$(ports_said)"
    [ "$OTHER_PORTS" = 0 ] || note "   Switchboard uses $(ports_words) instead."
  elif [ "$HERE_BEFORE" = 1 ]; then row ok "Ports" "$(ports_words), for the Switchboard already here"
  else row ok "Ports" "$(ports_words) are free"; fi

  # Services, and staying up after logout
  case "$MODE" in
    systemd) row ok "Services" "systemd user services" ;;
    launchd) row ok "Services" "LaunchAgents, started when you log in" ;;
    *) if [ "$NO_SERVICE" = 1 ]; then row info "Services" "background processes (--no-service)"
       elif [ "$OSN" = linux ] && command -v systemctl >/dev/null; then
         row warn "Services" "no systemd user session; background processes"
         note "${YEL}${G_WARN}${R}  systemd is here, but not for this login (often after su or sudo -u)."
         note "   Background processes stop at reboot. For services, log in as $(id -un)"
         note "   directly (over ssh or at the console) and run this again."
       else row info "Services" "background processes (no systemd here); they stop at reboot"; fi ;;
  esac
  if [ "$MODE" = systemd ]; then
    if loginctl show-user "$(id -un)" -p Linger 2>/dev/null | grep -q yes; then
      row ok "After logout" "keeps running (linger is on)"
    else
      row warn "After logout" "stops: linger is off"
      note "${YEL}${G_WARN}${R}  systemd stops your user services when you log out, and a headless box"
      note "   usually has nobody logged in. To keep Switchboard running, run this"
      note "   once (it asks for your password):"
      note "     ${ACC}sudo loginctl enable-linger $(id -un)${R}"
    fi
  fi

  # Disk
  kb=$(df -Pk "$HOME" 2>/dev/null | awk 'NR == 2 {print $4}' || true)
  case "$kb" in
    ''|*[!0-9]*) row info "Disk" "free space not known" ;;
    *) human=$(awk -v k="$kb" 'BEGIN { if (k >= 1048576) printf "%.1f GB", k / 1048576; else printf "%d MB", k / 1024 }')
       need=204800; [ "$HUB_SRC" = build ] && need=2097152
       if [ "$kb" -lt "$need" ]; then
         row warn "Disk" "$human free"
         note "${YEL}${G_WARN}${R}  Space is low. The server needs little; building the hub needs about 2 GB."
       else row ok "Disk" "$human free in your home folder"; fi ;;
  esac

  # A laptop?
  battery=0
  if [ "$OSN" = mac ]; then pmset -g batt 2>/dev/null | grep -q InternalBattery && battery=1
  else for t in /sys/class/power_supply/*/type; do [ -r "$t" ] && [ "$(cat "$t" 2>/dev/null)" = Battery ] && battery=1; done; fi
  if [ "$battery" = 1 ]; then
    row warn "Power" "runs on a battery: this looks like a laptop"
    note "${D}${G_INFO}${R}  That works. The server is happiest on a computer that stays on, though:"
    note "   while this one sleeps or has its lid closed, your phone and other"
    note "   computers can't reach the board."
  else row ok "Power" "no battery, so it can stay on"; fi

  # The hub
  case "$HUB_SRC" in
    given) row ok "Hub" "the one from --hub-binary" ;;
    dist) row ok "Hub" "a ready-made one" ;;
    build) row ok "Hub" "builds with Rust (a few minutes the first time)" ;;
    *) if [ "$NO_HUB" = 1 ]; then row info "Hub" "skipped (--no-hub)"
       else
         row warn "Hub" "no Rust and no ready-made hub"
         note "${YEL}${G_WARN}${R}  Without the hub there are no terminals, and computers can't link with a"
         note "   code (ssh only). To add it later, install Rust from ${ACC}https://rustup.rs${R}"
         note "   and run this again."
       fi ;;
  esac

  if command -v ssh >/dev/null; then row ok "ssh" "here, for computers added over ssh"
  else row info "ssh" "not here: computers link with a code instead"; fi
  row info "Time zone" "$TZNAME"

  if [ -n "$NOTES" ]; then printf '\n' >&3; printf '%s' "$NOTES" | sed 's/^/  /' >&3; fi
  if [ -n "$TAKEN" ] && [ "$OTHER_PORTS" = 0 ]; then
    if ports_can_ask; then ports_ask >&3; else ports_stop; fi
  fi
fi

# ---------------------------------------------------------------- the server
# Read the existing settings completely before replacing the file.
save_env() {
  if [ -e "$SHARE/env" ] || [ -L "$SHARE/env" ]; then
    { grep -v "^export $1=" "$SHARE/env" || [ "$?" = 1 ]; } > "$SHARE/env.new" || die "could not copy $(tilde "$SHARE/env")."
  else
    : > "$SHARE/env.new"
  fi
  printf 'export %s=%s\n' "$1" "$2" >> "$SHARE/env.new"
  mv -f "$SHARE/env.new" "$SHARE/env"
}
s_server() {
  mkdir -p "$SHARE" "$BIN" "$CFG"
  NEW="$SHARE/app.new"
  rm -rf "$NEW"
  mkdir -p "$NEW/agent" "$NEW/install"
  cp -R "$REPO/server" "$NEW/server"
  find "$NEW/server" -name '__pycache__' -prune -exec rm -rf {} +
  # The key updates are checked with (serverctl.py). A copy that brings none keeps the one that is here.
  if [ ! -f "$NEW/server/update.pub" ] && [ -f "$APP/server/update.pub" ]; then cp "$APP/server/update.pub" "$NEW/server/update.pub"; fi
  cp "$REPO/agent/sb.py" "$NEW/agent/sb.py"
  cp "$HERE/setup.py" "$NEW/install/setup.py"
  # The terminal schemes the server checks a saved scheme against (server.py SCHEMES_JSON): without it every save
  # falls back to the default scheme.
  SCH=native/crates/sb-core/src/term/schemes.json
  mkdir -p "$NEW/$(dirname "$SCH")"
  cp "$REPO/$SCH" "$NEW/$SCH"
  # What Settings > Server shows as this server's version (serverctl.py).
  if [ -f "$REPO/VERSION" ]; then cp "$REPO/VERSION" "$NEW/VERSION"; elif [ -n "$VERSION" ]; then
    printf '%s\n' "$VERSION" > "$NEW/VERSION"
    local code; code=$("$PY" -B "$NEW/server/serverctl.py" codeprint "$NEW" 2>/dev/null || true)
    [ -z "$code" ] || printf 'code %s\n' "$code" >> "$NEW/VERSION"
  fi
  [ ! -d "$SHARE/app.old" ] || die "the server from before is still in $(tilde "$SHARE/app.old") and could not be put back, so nothing was changed."
  rm -rf "$BIN/switchboard-hub.old" "$HUB_UNIT.old"
  [ ! -d "$PY_OWN" ] || rm -rf "$PY_OWN.old"
  # The old server stays as app.old until the new one has answered (see put_back).
  if [ -d "$APP" ]; then SWAPPED=1; mv "$APP" "$SHARE/app.old"; fi
  mv "$NEW" "$APP"
  # Switchboard's own Python goes in with the server. The one it replaces stays as python.old until the new server
  # has answered (see put_back).
  if [ "$PY_NEW" = 1 ]; then
    rm -rf "$PY_OWN.old"
    [ -d "$PY_OWN" ] && mv "$PY_OWN" "$PY_OWN.old"
    mv "$PY_OWN.new" "$PY_OWN"
    PY_NEW=0
    PY="$PY_OWN/bin/python3"
    say "Python in $PY_OWN"
  fi
  app_aside
  if { [ -e "$BIN/switchboard" ] || [ -L "$BIN/switchboard" ]; } && ! is_our_ctl "$BIN/switchboard"; then
    if [ -d "$BIN/switchboard" ] || [ -e "$BIN/switchboard-before" ] || [ -L "$BIN/switchboard-before" ]; then
      die "Move $(tilde "$BIN/switchboard") somewhere safe before installing."
    fi
    CTL_ASIDE=1
    mv "$BIN/switchboard" "$BIN/switchboard-before"
    say "A program that was at $(tilde "$BIN/switchboard") is now $(tilde "$BIN/switchboard-before")"
  fi
  # (each file a part or a repair needs is written beside its place and moved in, so a run that is killed leaves no half.
  # Two commands, not "a && b": set -e lets a failed a go by, and a full disk has to end the run.)
  install -m 755 "$HERE/switchboard" "$BIN/switchboard.new"
  mv -f "$BIN/switchboard.new" "$BIN/switchboard"
  # (other settings somebody put in this file stay)
  save_env SWITCHBOARD_TZ "$TZNAME"
  say "Server in $APP"
  detail "$(tilde "$APP")"
}

# ---------------------------------------------------------------- the hub and the nodes
build() {  # $1 = crate; prints the path of the binary it built
  ( cd "$REPO/native" && "$CARGO" build --release --locked -q -p "$1" >&2 9>&- 4>&- ) || return 1
  echo "$REPO/native/target/release/$2"
}
s_hub() {
  if [ "$HUB_SRC" = dist ]; then HUB_BIN="$REPO/native/dist/switchboard-hub-$OSN"; fi
  if [ -z "$HUB_BIN" ] && [ -n "$CARGO" ]; then
    say "Building switchboard-hub with Rust (a few minutes the first time)..."
    HUB_BIN=$(build sb-hub switchboard-hub) || die "the hub did not build. Run again with --no-hub to install without terminals."
  fi
  if [ -n "$HUB_BIN" ]; then
    [ -f "$HUB_BIN" ] || die "there is no hub at $HUB_BIN."
    "$HUB_BIN" --version >/dev/null 2>&1 || die "$HUB_BIN does not run on this computer (is it built for another system?)."
    install -m 755 "$HUB_BIN" "$BIN/switchboard-hub.new"
    if [ "$SWAPPED" = 1 ] && [ -f "$BIN/switchboard-hub" ]; then
      cp -p "$BIN/switchboard-hub" "$BIN/switchboard-hub.old.new"
      mv -f "$BIN/switchboard-hub.old.new" "$BIN/switchboard-hub.old"
    fi
    mv -f "$BIN/switchboard-hub.new" "$BIN/switchboard-hub"
    say "Hub: $("$BIN/switchboard-hub" --version)"
    detail "$("$BIN/switchboard-hub" --version), terminals and linking with a code"
  elif [ -x "$BIN/switchboard-hub" ]; then
    say "This copy has no hub, so the one that is installed stays as it is. To remove it, use --no-hub."
    detail "The one that is installed stays"
  else
    NO_HUB=1
    say "Rust is not installed, so the hub can't be built here, and there is no ready-made one."
    say "Switchboard works without it, but with no terminals and no linking computers with a code (ssh only)."
    say "To add it later: install Rust from https://rustup.rs, then run this script again."
    warn "Skipped, so computers are added over ssh"
  fi
}

publish_downloads() {
  local live="$1"
  DL_SWAP="$live"
  if [ -d "$live" ]; then
    rm -rf "$live.old"
    mv "$live" "$live.old"
  fi
  if ! mv "$live.new" "$live"; then
    [ ! -d "$live.old" ] || mv "$live.old" "$live"
    die "could not replace $(tilde "$live")."
  fi
  DL_SWAP=""
  rm -rf "$live.old"
}
s_downloads() {
  # A killed copy can leave partial binaries or the last kit's checksum list.
  rm -rf "${DL:?}.new"
  mkdir -p "$DL.new"
  cp "$REPO/agent/sb.py" "$DL.new/sb.py"
  for f in switchboard-node-mac switchboard-node-linux switchboard-node.exe; do
    for d in "$NODE_DIR" "$REPO/native/dist"; do
      [ -n "$d" ] && [ -s "$d/$f" ] && { cp "$d/$f" "$DL.new/$f"; break; }
    done
  done
  own="switchboard-node-$OSN"
  if [ ! -s "$DL.new/$own" ] && [ "$NO_HUB" = 0 ] && [ -n "$CARGO" ]; then
    say "Building switchboard-node for this computer's kind ($OSN)..."
    b=$(build sb-node switchboard-node) && cp "$b" "$DL.new/$own"
  fi
  chmod 644 "$DL.new"/*
  # Switchboard's own Python for the computers that link to this server (install-agent.sh downloads the one for its
  # kind, and checks it against the SHA256SUMS beside it). A kit that carries it laid out makes the archive here.
  rm -rf "$SHARE/downloads/python.new"
  mkdir -p "$SHARE/downloads/python.new"
  for f in "$REPO"/python/python-*.tar.gz ${PY_TMP:+"$PY_TMP"/python-*.tar.gz}; do [ -f "$f" ] && cp "$f" "$SHARE/downloads/python.new/"; done
  for d in "$REPO"/python/*/; do
    k=$(basename "$d")
    [ -x "${d}bin/python3" ] && [ ! -f "$SHARE/downloads/python.new/python-$k.tar.gz" ] || continue
    rm -rf "$SHARE/downloads/python.tmp"; mkdir -p "$SHARE/downloads/python.tmp"
    cp -R "${d%/}" "$SHARE/downloads/python.tmp/python"
    tar -czf "$SHARE/downloads/python.new/python-$k.tar.gz" -C "$SHARE/downloads/python.tmp" python
    rm -rf "$SHARE/downloads/python.tmp"
  done
  pys=$(cd "$SHARE/downloads/python.new" && ls python-*.tar.gz 2>/dev/null | tr '\n' ' ' || true)
  # (a kit with none leaves what an earlier install put there: it is the Python this server still runs with)
  if [ -n "$pys" ]; then
    ( cd "$SHARE/downloads/python.new" && chmod 644 ./python-*.tar.gz && if command -v sha256sum >/dev/null; then sha256sum python-*.tar.gz > SHA256SUMS; else shasum -a 256 python-*.tar.gz > SHA256SUMS; fi )
    publish_downloads "$SHARE/downloads/python"
    say "  ready: Python for $(printf '%s' "$pys" | sed 's/python-//g; s/\.tar\.gz//g; s/ $//; s/ /, /g')"
  else
    rm -rf "$SHARE/downloads/python.new"
  fi
  ( cd "$DL.new" && if command -v sha256sum >/dev/null; then sha256sum -- * > SHA256SUMS; else shasum -a 256 -- * > SHA256SUMS; fi )
  publish_downloads "$DL"
  for f in install-agent.sh install-agent.ps1; do [ -f "$HERE/$f" ] && install -m 644 "$HERE/$f" "$SHARE/downloads/$f"; done
  local ready="" missing=""
  for f in switchboard-node-mac switchboard-node-linux switchboard-node.exe; do
    if [ -s "$DL/$f" ]; then say "  ready: $f"; else say "  missing: $f (Add a computer can't link that kind of computer with a code yet; see docs/install.md)"; fi
    case "$f" in *mac) k=Mac ;; *linux) k=Linux ;; *) k=Windows ;; esac
    if [ -s "$DL/$f" ]; then ready="$ready${ready:+, }$k"; else missing="$missing${missing:+, }$k"; fi
  done
  detail "The helper${ready:+, and linking with a code for $ready}"
  [ -z "$missing" ] || warn "No switchboard-node for $missing: add those over ssh"
}

# ---------------------------------------------------------------- services
exec_of() {
  case "$1" in
    server) echo "$PY|-u|$APP/server/server.py" ;;
    hub) echo "$BIN/switchboard-hub" ;;
    downloads) echo "$PY|$APP/server/downloads.py|--port|$DL_PORT|--directory|$SHARE/downloads" ;;
  esac
}
desc_of() {
  case "$1" in
    server) echo "Switchboard (Claude Code sessions across your machines)" ;;
    hub) echo "Switchboard hub (terminals and linked machines)" ;;
    downloads) echo "Switchboard downloads for Add a machine" ;;
  esac
}
# A path as text inside a plist.
xml() { printf '%s\n' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
# A command for a unit's ExecStart=, each word in quotes: systemd splits on spaces, and reads % and $ specially,
# and \ and " inside the quotes. (A home folder with a space in its name made a unit that could not start.)
unit_cmd() {  # $1 = the words, with | between them
  printf '%s\n' "$1" | tr '|' '\n' | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/%/%%/g' -e 's/\$/$$/g' -e 's/.*/"&"/' | tr '\n' ' ' | sed 's/ $//'
}
unit_path() { printf '%s\n' "$1" | sed 's/%/%%/g'; }

# What starts when you log in, and how to turn it off. Said before it's set up, and again at the end.
login_words() {
  if [ "$MODE" = plain ]; then echo "The server doesn't start by itself. After a restart, run: switchboard start"
  else
    echo "The server starts when you log in, because your other computers and phones need it."
    echo "To turn that off, install again with --no-service."
  fi
}

# Where an earlier install's hub was told to listen, if its service file says: this writes that file again, and a hub
# kept to one address must not come back on every one, also when --no-service or --service changes what starts it.
# Background processes have it in env.
hub_listen() {
  local v="" d
  for d in "$SVC_DIR" env "$SVC_OFF"; do
    [ -z "$v" ] || break
    if [ "$d" = env ]; then
      v=$(sed -n 's/^export SWITCHBOARD_HUB_LISTEN=//p' "$SHARE/env" 2>/dev/null | tr -d "\"'" | tail -n 1 || true)
    elif [ "$OSN" = mac ]; then
      v=$("$PY" -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb"))["EnvironmentVariables"]["SWITCHBOARD_HUB_LISTEN"])' \
            "$d/com.switchboard.hub.plist" 2>/dev/null || true)
    else
      v=$(sed -n 's/^Environment="\{0,1\}SWITCHBOARD_HUB_LISTEN=\([^" ]*\).*/\1/p' "$d/switchboard-hub.service" 2>/dev/null | tail -n 1 || true)
    fi
  done
  case "$v" in *[!0-9a-fA-F.:\[\]]*) ;; *) printf '%s' "$v" ;; esac
}

# --no-service and --standby: an earlier install's services would start the server again with the computer. Their
# files are kept, for where the hub listens and for put_back; the next install that has services writes new ones.
services_off() {  # $1 = where the hub listened
  local f
  for f in $SVC_FILES; do
    if [ ! -f "$SVC_DIR/$f" ]; then
      [ "$OSN" = mac ] || remove_start_link "${f%.service}"
      continue
    fi
    [ "$OSN" != mac ] || launchctl bootout "gui/$(id -u)/${f%.plist}" 2>/dev/null || true
    WENT_OFF="$WENT_OFF $f"  # (first, so that put_back turns it on again wherever this stops)
    mkdir -p "$SVC_OFF" && mv -f "$SVC_DIR/$f" "$SVC_OFF/$f" || die "could not turn off $SVC_DIR/$f, which starts Switchboard with this computer."
    [ "$OSN" = mac ] || unit_off "${f%.service}"
  done
  [ -n "$WENT_OFF" ] || return 0
  [ "$OSN" = mac ] || systemctl --user daemon-reload >/dev/null 2>&1 || true
  # The switchboard command reads env where the services had this in their own files.
  if [ "$1" != "0.0.0.0:$HUB_PORT" ] || grep -q '^export SWITCHBOARD_HUB_LISTEN=' "$SHARE/env" 2>/dev/null; then
    save_env SWITCHBOARD_HUB_LISTEN "$1"
  fi
  say "Switchboard no longer starts with this computer."
}

ANSWER_URL="${SWITCHBOARD_INSTALL_CHECK_URL:-http://127.0.0.1:$PORT/api/summary}"
answers() {
  "$PY" -c '
import json, sys, urllib.request
class Direct(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None
url = sys.argv[1]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), Direct())
with opener.open(url, timeout=2) as response:
    if url.endswith("/api/summary"):
        data = json.loads(response.read(2 << 20))
        if not isinstance(data, dict) or not all(type(data.get(k)) is int for k in
                ("sessions", "running", "cold", "online", "machines")):
            sys.exit(1)
' "${1:-$ANSWER_URL}" 2>/dev/null
}
# Whether the server that is here runs: it is on the ports from before, not on the ones this install gives it.
was_running() { answers "${SWITCHBOARD_INSTALL_CHECK_URL:-http://127.0.0.1:${PORTS_WAS%%,*}/api/summary}"; }

# With --no-hub, a hub from an earlier install goes: the server takes that file for "this home has a hub", and one
# that never answers looks like a hub that is down. Until the new server has answered it is kept as .old (put_back).
hub_out() {
  [ "$NO_HUB" = 1 ] && [ -e "$BIN/switchboard-hub" ] || return 0
  if [ "$SWAPPED" = 1 ]; then mv -f "$BIN/switchboard-hub" "$BIN/switchboard-hub.old"
  else rm -f "$BIN/switchboard-hub"; fi
  say "The hub that was here is stopped and removed (--no-hub). Computers that were linked with a code can be added again over ssh."
  detail "The hub that was here is removed"
}
hub_unit_out() {
  if [ "$SWAPPED" = 1 ] && [ -f "$HUB_UNIT" ]; then mv -f "$HUB_UNIT" "$HUB_UNIT.old"
  else rm -f "$HUB_UNIT"; fi
}

s_services() {
  if was_running; then WAS_UP=1; fi
  STOPPED=1
  local listen; listen=$(hub_listen); listen=${listen:-0.0.0.0:$HUB_PORT}
  "$BIN/switchboard" stop >/dev/null 2>&1 || true
  [ "$PORTS" = "$PORTS_FILE" ] || listen="${listen%:*}:$HUB_PORT"
  ports_keep
  hub_out
  if [ "$STANDBY" = 0 ]; then
    if [ "$NO_SERVICE" = 1 ]; then : >"$BY_HAND"; else rm -f "$BY_HAND"; fi
  fi
  PARTS="server downloads"; [ "$NO_HUB" = 0 ] && PARTS="server hub downloads"
  if [ "$MODE" = systemd ]; then
    U="$HOME/.config/systemd/user"; mkdir -p "$U"
    for p in server hub downloads; do
      n=switchboard; [ "$p" = server ] || n="switchboard-$p"
      if ! echo "$PARTS" | grep -qw "$p"; then hub_unit_out; unit_off "$n"; continue; fi  # (in this order: put_back goes by the .old file)
      {
        printf '[Unit]\nDescription=%s\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\n' "$(desc_of "$p")"
        printf 'WorkingDirectory=%s\nExecStart=%s\nEnvironment=SWITCHBOARD_TZ=%s\nEnvironment=PYTHONDONTWRITEBYTECODE=1\n' "$(unit_path "$APP")" "$(unit_cmd "$(exec_of "$p")")" "$TZNAME"
        # (settings of one's own, kept outside this file, which every update writes again; the "-": it may not be there)
        [ "$p" = server ] && printf 'EnvironmentFile=-%s\n' "$(unit_path "$CFG/server.env")"
        [ "$p" = hub ] && printf 'Environment=SWITCHBOARD_HUB_LISTEN=%s\n' "$listen"
        printf 'Restart=always\nRestartSec=3\nNoNewPrivileges=yes\n\n[Install]\nWantedBy=default.target\n'
      } > "$U/$n.service.new"
      mv -f "$U/$n.service.new" "$U/$n.service"
    done
    systemctl --user daemon-reload
    for p in $PARTS; do n=switchboard; [ "$p" = server ] || n="switchboard-$p"; systemctl --user enable "$n" >/dev/null 2>&1; done
    detail "$(for p in $PARTS; do n=switchboard; [ "$p" = server ] || n="switchboard-$p"; printf '%s ' "$n"; done | sed 's/ $//; s/ /, /g'), in systemctl --user"
    rm -rf "${SHARE:?}/run/services-off"
  elif [ "$MODE" = launchd ]; then
    LA="$HOME/Library/LaunchAgents"; LOGS="$HOME/Library/Logs/Switchboard"; mkdir -p "$LA" "$LOGS"
    for p in server hub downloads; do
      f="$LA/com.switchboard.$p.plist"
      if ! echo "$PARTS" | grep -qw "$p"; then launchctl bootout "gui/$(id -u)/com.switchboard.$p" 2>/dev/null || true; hub_unit_out; continue; fi
      args=$(exec_of "$p" | tr '|' '\n' | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's#.*#    <string>&</string>#')
      cat > "$f.new" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>com.switchboard.$p</string>
  <key>ProgramArguments</key><array>
$args
  </array>
  <key>WorkingDirectory</key><string>$(xml "$APP")</string>
  <key>EnvironmentVariables</key><dict>
    <key>SWITCHBOARD_TZ</key><string>$(xml "$TZNAME")</string>$([ "$p" != hub ] || printf '\n    <key>SWITCHBOARD_HUB_LISTEN</key><string>%s</string>' "$listen")
    <key>PYTHONDONTWRITEBYTECODE</key><string>1</string>
    <key>PATH</key><string>$(xml "$BIN"):/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$(xml "$LOGS/$p.log")</string>
  <key>StandardErrorPath</key><string>$(xml "$LOGS/$p.log")</string>
</dict></plist>
EOF
      mv -f "$f.new" "$f"
    done
    detail "com.switchboard.* in ~/Library/LaunchAgents"
    rm -rf "${SHARE:?}/run/services-off"
  else
    [ "$NO_SERVICE" = 0 ] || services_off "$listen"
    detail "Started and stopped by the switchboard command"
  fi
}

ok=""
# (the two settings are for this script's own tests)
ANSWER_WAIT="${SWITCHBOARD_INSTALL_WAIT:-60}"
case "$ANSWER_WAIT" in ''|*[!0-9]*) ANSWER_WAIT=60 ;; esac
wait_for_answer() {
  # Check immediately and after each sleep, including the last one. Giving up
  # without that last check can roll back a server that has just come up.
  local left=$ANSWER_WAIT deadline=$((SECONDS + 10#$ANSWER_WAIT))
  while ! answers; do
    [ "$left" -gt 0 ] && [ "$SECONDS" -lt "$deadline" ] || return 1
    sleep 1
    left=$((10#$left - 1))
  done
  return 0
}
s_start() {
  start_parts >/dev/null
  if wait_for_answer; then ok=1; fi
  "$BIN/switchboard" status
  # On a terminal a failure shows the end of this step's output, so put the server's own last lines there.
  [ -n "$ok" ] || [ "$FANCY" = 0 ] || "$BIN/switchboard" logs 8 2>&1 | grep -v '^== ' || true
  if [ -z "$ok" ] && [ "$SWAPPED" = 1 ]; then
    put_back
    [ "$PUT_BACK" = 1 ] || die "the new server did not start. See: switchboard logs."
    SAID_BACK=1
    if [ -n "$BACK_DOWN" ]; then
      local list; list=$(printf '%s' "$BACK_DOWN" | sed 's/ /, /g')
      die "the new server did not start, so the one that was here before was put back, but did not start: $list. Run: switchboard start --missing"
    fi
    die "the new server did not start, so the one that was here before was put back and started again. See: switchboard logs"
  fi
  [ -n "$ok" ] || die "the server did not start. See: switchboard logs"
  keep_new
  ports_devices
  [ "$MODE" = systemd ] && ! loginctl show-user "$(id -un)" -p Linger 2>/dev/null | grep -q yes && \
    say "Tip: to keep Switchboard running while you're logged out, run: sudo loginctl enable-linger $(id -un)"
  case ":$PATH:" in *":$BIN:"*) ;; *) say 'For this terminal, run: export PATH="$HOME/.local/bin:$PATH"' ;; esac
  detail "$("$BIN/switchboard" status | sed -n 's/^  \([a-z]*\) .* running$/\1/p' | tr '\n' ' ' | sed 's/ $//; s/ /, /g') answering"
}

# ---------------------------------------------------------------- this computer links itself
# Asked only when this computer has no link yet; `switchboard link --first` then links it only if the server has no
# computers either (3: it has, so nothing is done). It never fails the install.
link_maybe() { [ "$NO_LINK" = 0 ] && [ "$NO_HUB" = 0 ] && [ "$NO_START" = 0 ] && [ ! -f "${SWITCHBOARD_NODE_CONFIG:-$CFG/node.json}" ]; }
s_link() {
  local said rc=0
  said=$("$BIN/switchboard" link --first 2>&1 9>&- 4>&-) || rc=$?
  case "$rc" in
    0) if [ "$HERE_BEFORE" = 0 ] && [ "$NEW_KEYS" = 1 ]; then KEYS=auto; if [ "$FANCY" = 1 ]; then STEP_TOTAL=$((STEP_TOTAL + 1)); fi; fi
       say "This computer is linked to its own server, so its chats show on the board."
       detail "Linked to its own server, so its chats show on the board" ;;
    3) say "This server has other computers already, so this one was not linked. To link it too, run: switchboard link"
       detail "Not linked: this server has other computers already"
       detail "To link this one too, run: switchboard link" ;;
    *) say "This computer could not be linked to its own server:"
       printf '%s\n' "$said" | sed 's/^/  /'
       say "The server is installed and running. To link this computer, run: switchboard link"
       warn "Not linked: $(printf '%s\n' "$said" | tail -n 1)"
       warn "The server runs. To link this computer: switchboard link" ;;
  esac
}

# ---------------------------------------------------------------- keys (--keys)
# Turns keys on (`switchboard keys on`: the mode in server.json, a restart, and a wait for the node here), then
# takes a code and a link for the next computer from the node. It never fails the install: the server runs either
# way, and what did not work is said with the line to run.
keys_maybe() { { [ "$KEYS" = 1 ] || [ "$KEYS" = auto ]; } && [ "$NO_START" = 0 ]; }
KEYS_CODE=""
KEYS_READY=0
s_keys() {
  local said="" rc=0
  if [ "$("$PY" "$APP/server/keys.py" mode 2>/dev/null || true)" = only ]; then
    # `keys on` would open the ports again, which --keys on an update was not asked to do
    say "Keys only is on here and stays on. --keys would have opened the ports to the network again."
    say "To open them, run: switchboard keys on"
    warn "Keys only stays on. To open the ports: switchboard keys on"
  else
    RESTART=1  # (it stops the server and starts it: if this ends in between, on_exit starts it)
    said=$("$BIN/switchboard" keys on 2>&1 9>&- 4>&-) || rc=$?
    RESTART=0
  fi
  if [ "$rc" != 0 ]; then
    say "Keys could not be turned on:"
    printf '%s\n' "$said" | sed 's/^/  /'
    say "The server is installed and running. To turn keys on, run: switchboard keys on"
    warn "Keys are not on: $(printf '%s\n' "$said" | head -n 1)"
    warn "To turn them on: switchboard keys on"
    return 0
  fi
  [ -z "$said" ] || say "Keys are on: use a pairing link, or a short code if a relay is set."
  [ -z "$said" ] || detail "Keys are on: computers can use a pairing link"
  # Only --keys asks for a new pairing offer.
  if [ "$KEYS" = 1 ]; then KEYS_READY=1; fi
}
# Only mint the offer once setup has finished choosing a relay.
make_offer() {
  local rc=0
  KEYS_CODE=$("$BIN/switchboard" code 2>&1 9>&- 4>&-) || rc=$?
  if [ "$rc" != 0 ]; then
    say "A code for the next computer could not be made:"
    printf '%s\n' "$KEYS_CODE" | sed 's/^/  /'
    say "To get one, run: switchboard code"
    warn "No code yet. To get one: switchboard code"
    KEYS_CODE=""
    return 0
  fi
  [ "$FANCY" = 1 ] || keys_next
}
keys_next() {  # what to do on the next computer, with the code and the link (each works once, for one computer)
  say "For the next computer (this works once, for a few minutes; 'switchboard code' gives another):"
  printf '%s\n' "$KEYS_CODE" | sed 's/^/  /'
  say "Mac or Linux: use install-agent.sh --pair CODE --node PATH"
  say "Windows: use install-agent.ps1 -Pair CODE -Node PATH"
  say "Use the helper installer from the unpacked server kit. Replace CODE with the code or quoted link and PATH with the switchboard-node file for that computer in native/dist."
}

# ---------------------------------------------------------------- optional settings (--set)
# It never fails the install: the server runs either way, and what didn't work is said.
sets_maybe() { [ -n "$SETS" ]; }
s_sets() {
  local said rc=0
  RESTART=1  # (as in s_keys)
  said=$("$PY" "$APP/install/setup.py" --set "$SETS" 2>&1 9>&- 4>&-) || rc=$?
  RESTART=0
  printf '%s\n' "$said"
  if [ "$rc" = 0 ]; then detail "Set: $SETS"
  else
    say "None of the optional settings changed. To see their names, run: switchboard setup --options"
    warn "Not set: $(printf '%s\n' "$said" | tail -n 1)"
    warn "To see their names: switchboard setup --options"
  fi
}

# ---------------------------------------------------------------- the steps
[ "$STANDBY" = 1 ] || login_words | while IFS= read -r l; do if [ "$FANCY" = 1 ]; then printf '  %s\n' "$l" >&3; else say "$l"; fi; done
if [ "$FANCY" = 1 ]; then
  STEP_TOTAL=3; [ "$NO_HUB" = 0 ] && STEP_TOTAL=4; [ "$NO_START" = 0 ] && STEP_TOTAL=$((STEP_TOTAL + 1))
  link_maybe && STEP_TOTAL=$((STEP_TOTAL + 1))
  keys_maybe && STEP_TOTAL=$((STEP_TOTAL + 1))
  sets_maybe && STEP_TOTAL=$((STEP_TOTAL + 1))
  section "Installing"
  case "$HUB_SRC" in build) hub_says="Building the hub with Rust (a few minutes the first time)" ;; *) hub_says="Putting the hub in place" ;; esac
  case "$MODE" in systemd) svc="systemd user services" ;; launchd) svc="LaunchAgents" ;; *) svc="background processes" ;; esac
fi
run_step "Putting the server in place" "Server in place" "Copying the server" s_server
if [ "$NO_HUB" = 0 ]; then
  run_step "The hub" "The hub" "${hub_says:-}" s_hub
fi
run_step "Downloads for Add a machine" "Downloads for Add a computer" "Getting the downloads ready" s_downloads

if [ "$FANCY" = 0 ]; then
  step "Running it ($MODE)"
  s_services
  [ "$NO_START" = 0 ] || keep_new
  if [ "$STANDBY" = 1 ]; then
    say "Installed as a standby: nothing runs. This computer can take over as the home computer."
    say "On the home computer, run: switchboard-node home move <this computer>"
    exit 0
  fi
  if [ "$NO_START" = 1 ]; then
    say "Installed. Start it with: ~/.local/bin/switchboard start"
    exit 0
  fi
  s_start
  if link_maybe; then step "This computer"; s_link; fi
  if keys_maybe; then step "Keys"; s_keys; fi
  if sets_maybe; then step "Optional settings"; s_sets; fi
else
  run_step "Running it ($MODE)" "Set up as $svc" "Setting up $svc" s_services
  [ "$NO_START" = 1 ] || run_step "Starting" "Started" "Starting Switchboard and waiting for it to answer" s_start
  if link_maybe; then run_step "This computer" "This computer" "Linking this computer to its own server" s_link; fi
  if keys_maybe; then run_step "Keys" "Keys" "Turning keys on" s_keys; fi
  if sets_maybe; then run_step "Optional settings" "Optional settings" "Saving the optional settings" s_sets; fi
fi

# The install is done. Setup waits for answers, and another update may run meanwhile.
keep_new
FINISHED=1
if [ "$seal_receipt" = 1 ] && receipt=$("$receipt_tool" --setup-receipt); then
  printf '%s\n' "$receipt"
fi
exec 9>&- 4>&-

# ---------------------------------------------------------------- first-run setup
SETUP_RAN=0
if [ "$NO_START" = 0 ] && [ "$NO_SETUP" = 0 ] && [ "$YES" = 0 ] && [ -t 0 ]; then
  if [ "$FANCY" = 1 ]; then
    section "First-run setup"
    "$PY" "$APP/install/setup.py" || printf '\n  Setup stopped. Run it again any time with: %sswitchboard setup%s\n' "$ACC" "$R" >&3
    SETUP_RAN=1
  else
    step "First-run setup"
    "$PY" "$APP/install/setup.py" || say "Setup stopped. Run it again any time with: switchboard setup"
    SETUP_RAN=1
  fi
elif [ "$FANCY" = 0 ]; then
  say ""
  say "Next: run 'switchboard setup' to pick the server's address, add your computers and choose the optional settings."
fi
# Someone is watching but setup didn't run: say once which optional settings this version brought (all off).
if [ "$NO_START" = 0 ] && [ "$SETUP_RAN" = 0 ] && [ -t 1 ]; then
  "$PY" "$APP/install/setup.py" --new-options 2>/dev/null || true
fi
if [ "$KEYS_READY" = 1 ]; then make_offer; fi
if [ "$FANCY" = 0 ]; then say ""; login_words; exit 0; fi

# ---------------------------------------------------------------- the summary (terminal only)
# Addresses: the one picked in setup first, then this machine on the network, its name, and Tailscale.
ADDRS=$("$PY" - "$APP/install" "$CFG/setup.json" "$OSN" <<'PY' 2>/dev/null || true
import json, os, shutil, socket, subprocess, sys
sys.path.insert(0, sys.argv[1])
import setup
out, seen = [], set()
def add(a, note):
    if a and a not in seen:
        seen.add(a); out.append((a, note))
try:
    add(json.load(open(sys.argv[2])).get('address'), 'picked in setup')
except Exception:
    pass
add(setup.lan_ip(), 'this computer on your network')
host = (socket.gethostname() or '').split('.')[0].lower()
avahi = sys.argv[3] == 'mac' or subprocess.run(['sh', '-c', 'pgrep -x avahi-daemon'], capture_output=True).returncode == 0
if host and host != 'localhost':
    add(f'{host}.local' if avahi else host, 'its name on your network' if avahi else 'its name, where your network knows it')
ips, dns = setup.tailscale()
add(dns, 'Tailscale, works away from home')
for x in ips[:1]:
    add(x, 'Tailscale address')
for a, n in out:
    print(f'{setup._host(a)}\t{n}')
PY
)
BONJOUR=1
# The kit carries python-zeroconf in server/vendor; the server falls back to it the same way.
if [ "$OSN" = linux ] && ! command -v avahi-publish >/dev/null \
  && ! "$PY" -c 'import sys; sys.path.append(sys.argv[1]); import zeroconf' "$APP/server/vendor" 2>/dev/null; then BONJOUR=0; fi

# A box with a border. Lines may carry colors; the padding counts only what shows. When a line is wider than the
# terminal, the box is drawn open on the right instead.
vis() { printf '%s' "$1" | sed $'s/\033\\[[0-9;]*m//g'; }
CARD=""
cl() { CARD="$CARD$*"$'\n'; }
card() {
  local inner=$((WIDTH - 6)) l v open=0
  while IFS= read -r l; do v=$(vis "$l"); [ "${#v}" -gt "$inner" ] && inner=${#v}; done <<<"${CARD%$'\n'}"
  [ $((inner + 6)) -gt "$(cols)" ] && open=1
  printf '\n  %s%s%s%s\n' "$D" "$BX_TL" "$(rep "$BX_H" $((inner + 2)))" "$([ "$open" = 0 ] && printf '%s' "$BX_TR")$R" >&3
  while IFS= read -r l; do
    v=$(vis "$l")
    if [ "$open" = 1 ]; then printf '  %s%s%s %s%s\n' "$D" "$BX_V" "$R" "$l" "$R" >&3
    else printf '  %s%s%s %s%s%s %s%s%s\n' "$D" "$BX_V" "$R" "$l" "$R" "$(rep ' ' $((inner - ${#v})))" "$D" "$BX_V" "$R" >&3; fi
  done <<<"${CARD%$'\n'}"
  printf '  %s%s%s%s\n' "$D" "$BX_BL" "$(rep "$BX_H" $((inner + 2)))" "$([ "$open" = 0 ] && printf '%s' "$BX_BR")$R" >&3
}

if [ "$STANDBY" = 1 ]; then
  cl "$B$GRN$G_OK$R  ${B}Switchboard is installed as a standby$R"
  cl ""
  cl "   Nothing runs. This computer can take over as the home computer."
  cl "   On the home computer, run ${ACC}switchboard-node home move <this computer>$R"
elif [ "$NO_START" = 1 ]; then
  cl "$B$GRN$G_OK$R  ${B}Switchboard is installed$R"
  cl ""
  cl "   Start it with ${ACC}switchboard start$R"
else
  parts="server :$PORT"; [ "$NO_HUB" = 0 ] && parts="$parts  $G_INFO  hub :$HUB_PORT"; parts="$parts  $G_INFO  downloads :$DL_PORT"
  cl "$B$GRN$G_OK$R  ${B}Switchboard is running$R"
  cl "   $D$parts$R"
fi
cl ""
if [ "$("$PY" "$APP/server/keys.py" mode 2>/dev/null || true)" = only ]; then
  ADDRS=""
  cl "Keys only is on. To pair a device once the server is running,"
  cl "run ${ACC}~/.local/bin/switchboard code$R and paste the link into the app."
elif [ -n "$ADDRS" ]; then
  cl "${B}Home addresses for the Switchboard desktop app$R"
  aw=0
  while IFS=$'\t' read -r a _; do u="http://$a:$PORT"; [ "${#u}" -gt "$aw" ] && aw=${#u}; done <<<"$ADDRS"
  while IFS=$'\t' read -r a n; do
    u="http://$a:$PORT"
    cl "   $ACC$u$R$(rep ' ' $((aw - ${#u} + 3)))$D$n$R"
  done <<<"$ADDRS"
  cl ""
fi
if [ -n "$ADDRS" ]; then
  if [ "$BONJOUR" = 1 ]; then
    cl "On this network the desktop app can find the server automatically."
  else
    cl "Choose Connect by address in the desktop app."
    cl "For automatic discovery, install ${ACC}avahi-utils$R or ${ACC}python3-zeroconf$R."
  fi
  cl "To pair a phone, open Settings > Devices in the desktop app."
  cl ""
fi
cl "${B}When you log in$R"
while IFS= read -r l; do cl "   $l"; done <<<"$(login_words)"
cl ""
cl "${B}Everyday commands$R"
cl "   ${ACC}switchboard status$R    ${D}is everything running?$R"
cl "   ${ACC}switchboard logs$R      ${D}the last lines of each part's log$R"
cl "   ${ACC}switchboard stop$R      ${D}stop it; switchboard start runs it again$R"
if [ "$SETUP_RAN" = 0 ]; then
  cl "   ${ACC}switchboard setup$R     next: the address, computers, optional settings"
else
  cl "   ${ACC}switchboard setup$R     ${D}change the address, computers, folders and settings$R"
fi
case ":$PATH:" in *":$BIN:"*) ;; *)
  cl ""
  cl "$YEL$G_WARN$R  For this terminal, run: "'export PATH="$HOME/.local/bin:$PATH"'
esac
card
if [ -n "$KEYS_CODE" ]; then printf '\n' >&3; keys_next | sed 's/^/  /' >&3; fi

# A QR code of the first address, for the server information page. Only when qrencode is already here.
first=$(printf '%s\n' "$ADDRS" | head -n 1 | cut -f 1)
if [ -n "$first" ] && [ "$NO_START" = 0 ] && [ "$UTF" = 1 ] && command -v qrencode >/dev/null && [ "$(cols)" -ge 40 ]; then
  printf '\n  %sScan for app information at http://%s:%s%s\n' "$D" "$first" "$PORT" "$R" >&3
  qrencode -t ANSIUTF8 -m 2 "http://$first:$PORT" 2>/dev/null | sed 's/^/  /' >&3 || true
fi
printf '\n  %sThe full install log is in %s%s\n\n' "$D" "$(tilde "$LOGF")" "$R" >&3
