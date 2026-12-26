# Goes easy on a build Mac that somebody is using. Sourced there, in native/, by the scripts that build on it:
#   . scripts/remote/easy.sh; easy         # the lowest priority, and half of the cores for cargo
#   easy_wait; cargo build ...             # not while something else builds there, or while the load is over 15
# It only waits before a build starts. One that runs is never held. SB_MAC_EASY=0 turns all of it off.
# SB_MAC_EASY_UNTIL (seconds since 1970) is when the waiting ends. release.py sets one for all of its builds there, and
# otherwise it's 4 hours after the first call. release.py shows the lines that start with "easy: waiting" and "easy: the".
EASY_LOAD=15
EASY_HOURS=4

_easy_stop() { echo "easy: $1, so nothing can tell whether the build Mac is free. SB_MAC_EASY=0 builds anyway" >&2; return 1; }

easy() {
  local cores
  [ "${SB_MAC_EASY:-1}" != 0 ] || return 0
  command -v sysctl >/dev/null || { _easy_stop "sysctl isn't there (PATH is $PATH)"; return 1; }
  cores=$(sysctl -n hw.ncpu) || cores=""
  case "$cores" in ''|*[!0-9]*) _easy_stop "sysctl didn't say how many cores there are"; return 1 ;; esac
  renice 19 -p $$ >/dev/null 2>&1 || true  # (what this shell starts gets it too)
  cores=$((cores / 2))
  [ "$cores" -ge 1 ] || cores=1
  export CARGO_BUILD_JOBS=$cores
  [ -n "${SB_MAC_EASY_UNTIL:-}" ] || SB_MAC_EASY_UNTIL=$(($(date +%s) + EASY_HOURS * 3600))
  export SB_MAC_EASY_UNTIL
  echo "easy: lowest priority, $cores cores"
}

# Sets why to the reason a build has to wait, or to nothing. Fails when it can't tell.
_easy_why() {
  local load rc=0
  why=""
  # (rustc and not cargo: "cargo run" stays for as long as the program it started)
  pgrep -x rustc >/dev/null || rc=$?
  case $rc in 0) why="something else is building there"; return 0 ;; 1) ;; *) _easy_stop "pgrep doesn't work"; return 1 ;; esac
  load=$(sysctl -n vm.loadavg | tr -d '{}' | tr , . | awk '{print $1}') || load=""
  case "$load" in ''|*[!0-9.]*) _easy_stop "sysctl didn't say what the load is"; return 1 ;; esac
  if awk -v l="$load" -v m="$EASY_LOAD" 'BEGIN {exit !(l > m)}'; then why="its load is $load, over $EASY_LOAD"; fi
}

easy_wait() {
  local why="" looks=0
  [ "${SB_MAC_EASY:-1}" != 0 ] || return 0
  while :; do
    _easy_why || return 1
    [ -n "$why" ] || break
    [ "$(date +%s)" -lt "$SB_MAC_EASY_UNTIL" ] || { echo "easy: the build Mac stayed busy for too long ($why). SB_MAC_EASY=0 builds anyway" >&2; return 1; }
    # (a line every ten minutes, so the wait can be seen)
    [ $((looks % 20)) != 0 ] || echo "easy: waiting for the build Mac, $why"
    looks=$((looks + 1))
    sleep "${SB_EASY_SLEEP:-30}"
  done
  [ $looks = 0 ] || echo "easy: the build Mac is free, going on"
}
