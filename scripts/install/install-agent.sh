#!/usr/bin/env bash
# Install the Switchboard helper on a computer that runs Claude Code (macOS or Linux), and link it to your server.
# No sudo. Usually pasted from the server's setup, like this:
#
#   curl -fsSL http://<server>:8131/install-agent.sh | bash -s -- --server <server> --code <code>
#
# Options:
#   --server ADDR     the Switchboard server (an address or name; its downloads are at http://ADDR:8131)
#   --downloads-port N, --hub-port N   the server's downloads and hub, when they aren't on 8131 and 8132 (the line
#                     from Add a computer has these when they are needed)
#   --code CODE       link with this code from Add a computer (needs the hub; no ssh into this computer)
#   --pair CODE       join a home computer that uses keys, with the code or the link "switchboard code" printed
#                     there (no address to type; needs --node PATH, or --server ADDR to download the node)
#   --relay URL       with --pair: the relay to find the home computer through, when a code needs one
#   --ssh-key "KEY"   let the server in over ssh with this public key, limited to the helper (no shell)
#   --name ID         this computer's id (lowercase letters and digits; default: from its name)
#   --label NAME      this computer's name in Switchboard (default: its own name)
#   --sb PATH         use this sb.py instead of downloading one
#   --node PATH       use this switchboard-node instead of downloading one
#   --update          replace a helper that is already here (by default it is kept)
#
# Python: the helper runs with Switchboard's own Python, in ~/.local/share/switchboard/python. When that is not here
# yet, it is downloaded from the server (http://ADDR:8131/python/, checked against the SHA256SUMS there). This
# computer's python3 (3.9 or newer) is used only when the server has none for this kind of computer, or when that
# one does not run here.
set -euo pipefail

BUNDLED=0
SERVER="" CODE="" SSHKEY="" NAME="" LABEL="" SB_SRC="" NODE_SRC="" UPDATE=0 PAIR="" RELAY="" DL_PORT=8131 HUB_PORT=8132
while [ $# -gt 0 ]; do
  case "$1" in
    --server|--downloads-port|--hub-port|--code|--pair|--relay|--ssh-key|--name|--label|--sb|--node)
      [ $# -gt 1 ] || { echo "install-agent.sh: $1 needs a value (see --help)" >&2; exit 2; } ;;
  esac
  case "$1" in
    --server) SERVER="$2"; shift ;;
    --downloads-port) DL_PORT="$2"; shift ;;
    --hub-port) HUB_PORT="$2"; shift ;;
    --code) CODE="$2"; shift ;;
    --pair) PAIR="$2"; shift ;;
    --relay) RELAY="$2"; shift ;;
    --ssh-key) SSHKEY="$2"; shift ;;
    --name) NAME="$2"; shift ;;
    --label) LABEL="$2"; shift ;;
    --sb) SB_SRC="$2"; shift ;;
    --node) NODE_SRC="$2"; shift ;;
    --bundled) BUNDLED=1 ;;
    --update) UPDATE=1 ;;
    -h|--help) sed -n '2,/^set -e/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) echo "install-agent.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done

say() { printf '%s\n' "$*"; }
die() { printf 'install-agent.sh: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  Linux) OSN=linux ;;
  Darwin) OSN=mac ;;
  *) die "this script is for macOS and Linux. On Windows, use install-agent.ps1 in PowerShell." ;;
esac
[ -z "$SERVER" ] || printf '%s' "$SERVER" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9.:_-]*$|^\[[0-9A-Fa-f:.]+\]$' || die "--server takes an address or a name, like 10.0.0.5 or studio.local"
for p in "$DL_PORT" "$HUB_PORT"; do
  case "$p" in ""|*[!0-9]*|??????*) die "--downloads-port and --hub-port take a port, like 8141" ;; esac
done
[ -z "$CODE" ] || printf '%s' "$CODE" | grep -Eq '^[A-Za-z0-9-]{4,20}$' || die "--code takes the code shown in Add a computer"
[ -z "$CODE$SSHKEY" ] || [ -n "$SERVER" ] || [ -n "$NODE_SRC" ] || die "--code needs --server (where to link)"
# --pair: a short code (letters, digits and dashes) or a switchboard://pair/ link. Checked before anything is changed.
[ -z "$PAIR" ] || [ -z "$CODE" ] || die "--pair and --code are two ways to join: use one."
[ -z "$PAIR" ] || { [ "${#PAIR}" -le 2000 ] && printf '%s' "$PAIR" | grep -Eq '^[A-Za-z0-9-]{4,40}$|^switchboard://pair/[A-Za-z0-9?&=%._~:/+-]+$'; } || die "--pair takes the code or the link that \"switchboard code\" printed on the home computer"
[ -z "$RELAY" ] || [ -n "$PAIR" ] || die "--relay goes with --pair"
[ -z "$RELAY" ] || printf '%s' "$RELAY" | grep -Eq '^https?://[][A-Za-z0-9.:_-]+(/[A-Za-z0-9._~:/%-]*)?$' || die "--relay takes a relay's address, like https://relay.example.com"
[ -z "$PAIR" ] || [ -n "$NODE_SRC" ] || [ -n "$SERVER" ] || die "--pair needs switchboard-node: pass --node PATH, or --server ADDR to download it from a home computer that still answers by address."

fetch() {  # $1 = url, $2 = file; curl, wget, or Python when neither is here
  if command -v curl >/dev/null; then curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null; then wget -q "$1" -O "$2"
  elif [ -n "${PY:-}" ]; then "$PY" -c 'import sys, urllib.request; open(sys.argv[2], "wb").write(urllib.request.urlopen(sys.argv[1], timeout=60).read())' "$1" "$2"
  else return 127
  fi
}
sha() {  # $1 = file
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null; then shasum -a 256 "$1" | cut -d ' ' -f 1
  else "$PY" -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$1"; fi
}
DL=""
[ -n "$SERVER" ] && DL="http://$SERVER:$DL_PORT/node"
TMP=$(mktemp -d)
stage=""
swap_lock=""
helper_stage=""
cleanup_install() {
  if [ -n "$helper_stage" ]; then rm -f "$helper_stage"; fi
  if [ -n "$stage" ]; then
    if [ -e "$stage/previous" ] || [ -L "$stage/previous" ]; then
      if [ ! -e "$PY_OWN" ] && [ ! -L "$PY_OWN" ]; then
        mv "$stage/previous" "$PY_OWN" || echo "Restore the previous Python from $stage/previous" >&2
      fi
    fi
    rm -rf "$stage/new"
    rmdir "$stage" 2>/dev/null || echo "Kept install files in $stage" >&2
  fi
  if [ -n "$swap_lock" ]; then rmdir "$swap_lock" || true; fi
  rm -rf "$TMP"
}
trap cleanup_install EXIT
trap 'exit 1' HUP INT TERM

# ---------------------------------------------------------------- Python: Switchboard's own, else this computer's
case "$(uname -m)" in arm64|aarch64) ARCH=arm64 ;; x86_64|amd64) ARCH=x86_64 ;; *) ARCH="" ;; esac
[ "$OSN" = mac ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] && ARCH=arm64
PY_OWN="$HOME/.local/share/switchboard/python"
py_runs() { "$1" -c 'import sys, ssl, hashlib; sys.exit(0 if sys.version_info >= (3, 9) else 1)' >/dev/null 2>&1; }
PY=""
publish_python() {
  mkdir "$PY_OWN.installing" || die "Another Python install may still be running. Check $PY_OWN.installing"
  swap_lock="$PY_OWN.installing"
  if [ -e "$PY_OWN" ] || [ -L "$PY_OWN" ]; then
    mv "$PY_OWN" "$stage/previous" || die "Could not move $PY_OWN"
  fi
  mv "$stage/new" "$PY_OWN" || die "Could not install $PY_OWN"
  rm -rf "$stage"
  stage=""
  rmdir "$swap_lock"
  swap_lock=""
  say "Python: Switchboard's own, in $PY_OWN"
}
own_python() {  # downloads and unpacks the server's Python for this kind of computer; 1 when there is none to use
  local name="python-$OSN-$ARCH.tar.gz" base="http://$SERVER:$DL_PORT/python" want
  [ -n "$SERVER" ] && [ -n "$ARCH" ] || return 1
  fetch "$base/SHA256SUMS" "$TMP/python.sums" 2>/dev/null || return 1
  want=$(awk -v n="$name" '$2 == n || $2 == "*"n {print $1; exit}' "$TMP/python.sums")
  [ -n "$want" ] || return 1  # the server has none for this kind of computer
  fetch "$base/$name" "$TMP/$name" 2>/dev/null || return 1
  [ "$(sha "$TMP/$name")" = "$want" ] || die "Python from $base did not match its checksum; nothing was changed."
  mkdir -p "$(dirname "$PY_OWN")" || return 1
  stage=$(mktemp -d "$PY_OWN.stage.XXXXXX") || return 1
  if mkdir "$stage/new" && tar -xzf "$TMP/$name" -C "$stage/new" --strip-components 1 2>/dev/null &&
     py_runs "$stage/new/bin/python3" && printf '%s\n' "$want" > "$stage/new/.pin"; then
    publish_python
    return 0
  fi
  rm -rf "$stage"
  stage=""
  say "(Switchboard's own Python does not run on this computer, so this computer's own is used.)"
  return 1
}
if [ -x "$PY_OWN/bin/python3" ] && py_runs "$PY_OWN/bin/python3"; then PY="$PY_OWN/bin/python3"
elif [ "$BUNDLED" = 1 ]; then
  tree="$(dirname "$0")/../../python/mac-$ARCH"
  py_runs "$tree/bin/python3" || die "Reinstall Switchboard to get Python for this Mac."
  mkdir -p "$(dirname "$PY_OWN")"
  stage=$(mktemp -d "$PY_OWN.stage.XXXXXX")
  cp -R "$tree" "$stage/new"
  py_runs "$stage/new/bin/python3" || die "Switchboard's Python could not start."
  publish_python
  PY="$PY_OWN/bin/python3"
elif own_python; then PY="$PY_OWN/bin/python3"
else PY=$(command -v python3 || true)
fi
if [ -z "$PY" ]; then
  say "Python 3 is not installed, and the server has none to give this kind of computer."
  say "The agent is a Python program (3.9 or newer)."
  case "$OSN" in
    mac) say "Install it with:  xcode-select --install" ;;
    linux) if command -v apt-get >/dev/null; then say "Install it with:  sudo apt-get install -y python3"
           elif command -v dnf >/dev/null; then say "Install it with:  sudo dnf install -y python3"
           else say "Install python3 with your package manager."; fi ;;
  esac
  exit 1
fi
"$PY" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)' || die "Python 3.9 or newer is needed."

sums_ok() {  # $1 = file, $2 = its name in SHA256SUMS
  [ -n "$DL" ] || return 0
  fetch "$DL/SHA256SUMS" "$TMP/SHA256SUMS" 2>/dev/null || { say "(no SHA256SUMS on the server; not checked)"; return 0; }
  local want got
  want=$(awk -v n="$2" '$2 == n || $2 == "*"n {print $1}' "$TMP/SHA256SUMS")
  got=$(sha "$1")
  # A list with no line for this file does not vouch for it: whoever can change the file can drop its line.
  [ -n "$want" ] || { say "(the server's SHA256SUMS has no line for $2)"; return 1; }
  [ "$want" = "$got" ]
}

# ---------------------------------------------------------------- the agent (sb.py)
SBDIR="$HOME/.claude/switchboard"
SB="$SBDIR/sb.py"
mkdir -p "$SBDIR"
if [ -f "$SB" ] && [ "$UPDATE" = 0 ]; then
  say "The agent is here already ($SB); keeping it. Use --update to replace it."
else
  if [ -n "$SB_SRC" ]; then cp "$SB_SRC" "$TMP/sb.py"
  elif [ "$(basename "$0")" = install-agent.sh ] && [ -f "$(dirname "$0")/../../agent/sb.py" ]; then cp "$(dirname "$0")/../../agent/sb.py" "$TMP/sb.py"
  elif [ -n "$DL" ]; then fetch "$DL/sb.py" "$TMP/sb.py" || die "could not download the agent from $DL/sb.py. Is the server running?"
  else die "where is the agent? Pass --server (to download it) or --sb PATH."
  fi
  sums_ok "$TMP/sb.py" sb.py || die "the agent from $DL did not match its checksum; nothing was changed."
  "$PY" -m py_compile "$TMP/sb.py" || die "the agent did not compile with $PY."
  helper_stage=$(mktemp "$SB.new.XXXXXX")
  cp "$TMP/sb.py" "$helper_stage" || die "Could not copy the helper to $SBDIR."
  mv -f "$helper_stage" "$SB"
  helper_stage=""
  "$PY" "$SB" install || die "the agent's installer failed (see above)."
  say "Agent installed: Claude Code's hooks, status line and the switchboard MCP server are set up in ~/.claude."
fi

# ---------------------------------------------------------------- link with a code, or pair with a key
# --code is the hub's code and its address; --pair is a home computer's code or link, and the node finds the home
# computer by its key (through the relay a code needs, or the one the link names). Either way the node is then set
# to run when you log in.
has_systemd() { [ "$OSN" = linux ] && command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1; }
if [ -n "$CODE$PAIR" ]; then
  NODE="$TMP/switchboard-node"
  if [ -n "$NODE_SRC" ]; then cp "$NODE_SRC" "$NODE"
  else
    fetch "$DL/switchboard-node-$OSN" "$NODE" || die "the server has no switchboard-node for $OSN yet. Add this computer over ssh instead (see docs/install.md)."
    sums_ok "$NODE" "switchboard-node-$OSN" || die "switchboard-node from $DL did not match its checksum; nothing was changed."
  fi
  chmod +x "$NODE"
  [ "$OSN" = mac ] && xattr -d com.apple.quarantine "$NODE" 2>/dev/null || true
  if [ -n "$PAIR" ]; then
    if [ -n "$RELAY" ]; then "$NODE" relay "$RELAY" || die "the relay could not be set (see above); nothing was paired."; fi
    args=(pair "$PAIR")
    # (the name shown on the home computer; its id there is made from it)
    if [ -n "$LABEL" ]; then args+=(--name "$LABEL"); elif [ -n "$NAME" ]; then args+=(--name "$NAME"); fi
    "$NODE" "${args[@]}" || die "pairing failed (see above). A code or a link works once, for a few minutes: get a new one with 'switchboard code' on the home computer."
  else
    args=(pair "$SERVER:$HUB_PORT" "$CODE")
    [ -n "$NAME" ] && args+=(--name "$NAME")
    [ -n "$LABEL" ] && args+=(--label "$LABEL")
    "$NODE" "${args[@]}" || die "linking failed (see above). Codes work once, for 10 minutes: get a new one with 'switchboard setup --code' on the server."
  fi
  if [ "$OSN" = mac ] || has_systemd; then
    "$NODE" install || die "the link is saved, but the node could not be set to run at login (see above)."
  else
    mkdir -p "$HOME/.local/bin" "$HOME/.local/share/switchboard"
    install -m 755 "$NODE" "$HOME/.local/bin/switchboard-node"
    pkill -f "$HOME/.local/bin/switchboard-node run" 2>/dev/null || true
    nohup "$HOME/.local/bin/switchboard-node" run >>"$HOME/.local/share/switchboard/node.log" 2>&1 &
    say "This computer has no user service manager, so switchboard-node is running in the background now."
    say "After a restart, start it again with: ~/.local/bin/switchboard-node run &"
  fi
fi

# ---------------------------------------------------------------- let the server in over ssh
if [ -n "$SSHKEY" ]; then
  case "$SSHKEY" in ssh-ed25519\ *|ssh-rsa\ *|ecdsa-sha2-*) ;; *) die "--ssh-key takes a public key (ssh-ed25519 ...)" ;; esac
  case "$SSHKEY" in *\"*|*\'*) die "--ssh-key has quotes in it; paste the key line exactly" ;; esac
  # The same names are refused as on Windows (install-agent.ps1): one that a shell could run, were it read another way.
  for sign in '$' '`' '%' '“' '”' '„' '‘' '’' '‚' '‛'; do
    case "$PY$SB" in *"$sign"*) die "--ssh-key can't be used here, because of the $sign in the path of $PY or $SB. The key was not added. Linking with a code works: run this with --code in place of --ssh-key." ;; esac
  done
  keybody=$(printf '%s' "$SSHKEY" | awk '{print $2}')
  mkdir -p "$HOME/.ssh" && chmod 700 "$HOME/.ssh"
  touch "$HOME/.ssh/authorized_keys" && chmod 600 "$HOME/.ssh/authorized_keys"
  # One line for this key, limited to the agent: no shell, no forwarding. A PTY is allowed (the hub's terminals).
  # (a path with more than plain letters and signs in it is in quotes for the shell; sshd reads \" as a quote)
  if [ -n "$(printf '%s' "$PY$SB" | LC_ALL=C tr -d 'A-Za-z0-9_/.@+=:,-')" ]; then
    in_quotes() { printf '%s' "$1" | LC_ALL=C sed -e "s/'/'\\\\''/g" -e 's/"/\\"/g'; }
    run="'$(in_quotes "$PY")' '$(in_quotes "$SB")'"
  else run="$PY $SB"; fi
  line="command=\"$run rpc\",no-port-forwarding,no-agent-forwarding,no-X11-forwarding $SSHKEY"
  { grep -vF "$keybody" "$HOME/.ssh/authorized_keys" || true; printf '%s\n' "$line"; } > "$HOME/.ssh/ak.tmp"
  mv "$HOME/.ssh/ak.tmp" "$HOME/.ssh/authorized_keys" && chmod 600 "$HOME/.ssh/authorized_keys"
  say "The server can now reach the agent here over ssh (and nothing else)."
  if [ "$OSN" = mac ]; then
    say "Make sure Remote Login is on: System Settings, General, Sharing, Remote Login."
  elif ! (command -v ss >/dev/null && ss -ltn 2>/dev/null | grep -q ':22 ') && ! pgrep -x sshd >/dev/null 2>&1; then
    say "No ssh server seems to be running here. Install and start one (for example: sudo apt-get install -y openssh-server)."
  fi
  say "Back on the server, add it as $(id -un)@$(hostname)."
fi

say "To start chats, open Switchboard and choose Install & sign in for the coding agent you want on this computer."
say ""
if [ -n "$CODE$PAIR" ]; then
  say "Done. This computer shows up in Switchboard within a minute."
elif [ -z "$SSHKEY" ]; then
  say "Helper installed. Existing links are unchanged. To link a new computer, run the line from Add a computer on the home computer."
fi
