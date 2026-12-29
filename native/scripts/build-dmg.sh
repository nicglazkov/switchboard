#!/usr/bin/env bash
# Build the Mac disk image on the Mac build host (SB_MAC_BUILD_HOST, see hosts.sh) and bring it back:
# the universal app, the universal "Install Switchboard" app, an Applications shortcut, the background from
# native/packaging/installer (make-installer-art.sh) and the window layout from branding.toml [dmg].
#   native/scripts/build-dmg.sh
# Output: native/dist/Switchboard-<version>.dmg
#
# Signing: ad hoc unless SB_SIGN_IDENTITY is set. With it, both apps and the image are signed with that Developer ID,
# and with SB_NOTARY_PROFILE (a notarytool profile saved on the build host) or SB_NOTARY_KEY_ID, SB_NOTARY_ISSUER and
# SB_NOTARY_KEY_PATH (an App Store Connect API key there) the image is also notarized and stapled. See scripts/remote/mac-dmg.sh, "Signing and notarizing".
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
sb_hosts SB_MAC_BUILD_HOST
sb_update_env
# Signing settings may also live in the hosts file; the environment still wins.
for v in SB_SIGN_IDENTITY SB_NOTARY_PROFILE SB_NOTARY_KEYCHAIN SB_MAC_EASY; do sb_host_opt $v || true; done
H=$SB_MAC_BUILD_HOST
REMOTE=${SB_REMOTE:-src/switchboard-dmg}  # SB_REMOTE: a separate build dir per worktree

# SB_SIGN_STEP (release.py): "build" brings back a list of what was built, and "sign" has exactly the files on that
# list signed. Nothing is sent or built again for it.
STEP=${SB_SIGN_STEP:-}

# The repo's layout, so build.rs finds branding.toml one level above native/.
sb_take_dir "$H" "$REMOTE" SB_REMOTE
if [ "$STEP" = sign ]; then
  scp -q dist/unsigned-mac.sha256 "$H:$REMOTE/native/dist/approved.sha256"
else
ssh -q $H "mkdir -p $REMOTE/native"
rsync -a --delete --exclude target --exclude dist ./ $H:$REMOTE/native/
rsync -a ../branding.toml $H:$REMOTE/
# The app carries the server kit (scripts/server-kit.sh): the server, the agent and the installer.
ssh -q $H "mkdir -p $REMOTE/agent $REMOTE/scripts"
rsync -a --delete --exclude __pycache__ ../server $H:$REMOTE/
rsync -a ../agent/sb.py $H:$REMOTE/agent/
rsync -a --delete --exclude __pycache__ ../scripts/install $H:$REMOTE/scripts/
# Switchboard's own Python in the kit, when asked for (SB_KIT_PYTHON=1): fetch-python.sh checks each download against
# its pinned SHA-256. Without it the installer uses the computer's own Python, or downloads the pinned build itself.
if [ "${SB_KIT_PYTHON:-0}" = 1 ]; then
  PYTMP=$(mktemp -d)
  trap 'rm -rf "${PYTMP:?}"' EXIT
  bash ../scripts/install/fetch-python.sh "$PYTMP" mac-arm64 mac-x86_64
  rsync -a --delete "$PYTMP/" $H:$REMOTE/python/
  rm -rf "$PYTMP"
  trap - EXIT
else
  ssh -q $H "rm -rf $REMOTE/python"
fi
fi  # (not for STEP=sign)
pass=()
for v in SB_SIGN_IDENTITY SB_NOTARY_PROFILE SB_NOTARY_KEYCHAIN SB_NOTARY_KEY_ID SB_NOTARY_ISSUER SB_NOTARY_KEY_PATH SHADERS SB_BUILD SB_SIGN_STEP \
  SB_UPDATE_PUBKEY SB_UPDATE_FEED SB_RELAY_DEFAULT SB_MAC_EASY SB_MAC_EASY_UNTIL; do
  [ -n "${!v:-}" ] && pass+=("$v=$(printf '%q' "${!v}")")
done
if [ -z "${SB_SIGN_IDENTITY:-}" ]; then
  ssh -q $H "${pass[*]:-} bash $REMOTE/native/scripts/remote/mac-dmg.sh"
else
  # An ssh session can't use the login keychain, so the signed build runs in the session of whoever is logged in on
  # the build Mac: launchd starts it there once, with no window. Its settings file is deleted as soon as launchd has
  # read it, and the script deletes itself first. However this ends, the job is taken out of launchd, which keeps one
  # whose process is gone. The first signing on a Mac may show a dialog asking to let codesign use the key; "Always
  # Allow" answers it for later builds.
  LOG=$REMOTE/sign.log JOB=com.switchboard.build-sign.$$
  S=(ssh -q -o ConnectTimeout=20 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 "$H")
  take_out() { "${S[@]}" "launchctl bootout gui/\$(id -u)/$JOB 2>/dev/null; rm -f $REMOTE/sign.sh $REMOTE/sign.plist" </dev/null >/dev/null 2>&1 || true; }
  trap take_out EXIT
  trap 'exit 130' INT TERM HUP
  # (both files in one call, so a connection that drops can't leave the settings there)
  { printf '#!/bin/bash\nrm -f "$0"\ncd ~\n'
    for kv in "${pass[@]}"; do printf 'export %s\n' "$kv"; done
    printf '{ bash %s/native/scripts/remote/mac-dmg.sh; printf "\\nSB_EXIT=%%s\\n" $?; } > %s 2>&1\n' "$REMOTE" "$LOG"
    printf 'launchctl bootout gui/$(id -u)/%s\n' "$JOB"
    sed -e "s|JOB|$JOB|" -e "s|SCRIPT|$REMOTE/sign.sh|" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>JOB</string>
  <key>ProgramArguments</key><array><string>/bin/bash</string><string>-c</string><string>cd &amp;&amp; exec /bin/bash "$HOME/SCRIPT"</string></array>
  <key>RunAtLoad</key><true/>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
</dict></plist>
PLIST
  } | "${S[@]}" "umask 077; cd $REMOTE && rm -f sign.log sign.sh sign.plist && awk '/^<[?]xml /{p=1} {print > (p ? \"sign.plist\" : \"sign.sh\")}'; cd; launchctl bootstrap gui/\$(id -u) $REMOTE/sign.plist; rc=\$?; rm -f $REMOTE/sign.plist; [ \$rc = 0 ] || rm -f $REMOTE/sign.sh; exit \$rc" \
    || { echo "build-dmg: the signed build could not start in the logged-in session on the build Mac. Is somebody logged in there?" >&2; exit 1; }
  echo "signing: running in the logged-in session on $H (answer any keychain dialog there)"
  # Until it says how it ended, launchd has it no more (somebody logged out), or it has no process on two looks in a
  # row (it was killed; right after the start there may be none yet). 60 looks without an answer are 15 minutes or more.
  idle=0 away=0
  while :; do
    case $("${S[@]}" "if grep -q '^SB_EXIT=' $LOG 2>/dev/null; then echo ended; elif ! p=\$(launchctl print gui/\$(id -u)/$JOB 2>/dev/null); then echo gone; elif echo \"\$p\" | grep -q 'pid = '; then echo runs; else echo idle; fi" </dev/null || true) in
      ended|gone) break ;;
      runs) idle=0 away=0 ;;
      idle) away=0 idle=$((idle + 1)); [ $idle -lt 2 ] || break ;;
      *) away=$((away + 1))
        [ $away -lt 60 ] || { echo "build-dmg: the build Mac stopped answering during the signing and hasn't come back. Is it on, and on the network? The signing may still be running there: once the Mac is back, stop it with  launchctl bootout gui/\$(id -u)/$JOB  and start again." >&2; exit 1; } ;;
    esac
    sleep 15
  done
  "${S[@]}" "cat $LOG" </dev/null || true
  "${S[@]}" "grep -q '^SB_EXIT=0' $LOG" </dev/null || { echo "build-dmg: the signed build failed (log above)" >&2; exit 1; }
fi
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p dist
scp -q "$H:$REMOTE/native/dist/Switchboard-$VER.dmg" dist/
if [ "$STEP" = build ]; then
  # mac-dmg already built the universal app, zip and matching symbols.
  scp -q "$H:$REMOTE/native/dist/Switchboard-mac.zip" "$H:$REMOTE/native/dist/Switchboard-mac.zip.build" dist/
  mkdir -p dist/symbols
  rsync -a "$H:$REMOTE/native/dist/symbols/" dist/symbols/
  # (the node and hub that are on the list, so the ones here are the ones that get signed)
  scp -q "$H:$REMOTE/native/dist/unsigned.sha256" dist/unsigned-mac.sha256
  scp -q "$H:$REMOTE/native/dist/switchboard-node-mac" "$H:$REMOTE/native/dist/switchboard-hub-mac" dist/
fi
if [ -n "${SB_SIGN_IDENTITY:-}" ]; then
  # The Developer ID signed app zip, node and hub replace build-mac.sh's ad hoc ones, for publish.sh and the server kit.
  scp -q "$H:$REMOTE/native/dist/Switchboard-mac.zip" "$H:$REMOTE/native/dist/switchboard-node-mac" "$H:$REMOTE/native/dist/switchboard-hub-mac" dist/
  codesign -dv dist/switchboard-node-mac 2>&1 | grep -E '^(Identifier|TeamIdentifier)='
fi
ls -l "dist/Switchboard-$VER.dmg"
