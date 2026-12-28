#!/usr/bin/env bash
# Build Switchboard.app (universal: Apple silicon + Intel) on the Mac build host (SB_MAC_BUILD_HOST, see hosts.sh)
# and bring the zip back.
#   native/scripts/build-mac.sh      (SHADERS=runtime|precompiled to force a mode)
# Output: native/dist/Switchboard-mac.zip  (ad hoc signed .app inside, with the server kit in Contents/Resources)
#         native/dist/symbols/<version>-<build>/  (.dSYM files for crash backtraces, not shipped)
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
sb_hosts SB_MAC_BUILD_HOST
H=$SB_MAC_BUILD_HOST
sb_update_env
REMOTE=${SB_REMOTE:-src/switchboard-native}  # SB_REMOTE: a separate build dir per worktree

sb_take_dir "$H" "$REMOTE" SB_REMOTE
rsync -a --delete --exclude "/$SB_DIR_MARK" --exclude target --exclude dist --exclude kit ./ ../branding.toml $H:$REMOTE/
# What the app's server kit is made of (scripts/server-kit.sh), in the repository's layout.
ssh -q $H "mkdir -p $REMOTE/kit/agent $REMOTE/kit/scripts $REMOTE/kit/native/crates/sb-core/src/term"
rsync -a --delete --exclude __pycache__ ../server $H:$REMOTE/kit/
rsync -a ../agent/sb.py $H:$REMOTE/kit/agent/
rsync -a crates/sb-core/src/term/schemes.json $H:$REMOTE/kit/native/crates/sb-core/src/term/
rsync -a --delete --exclude __pycache__ ../scripts/install $H:$REMOTE/kit/scripts/
# Switchboard's own Python in the kit, when asked for (SB_KIT_PYTHON=1): fetch-python.sh checks each download against
# its pinned SHA-256. Without it the installer uses the computer's own Python, or downloads the pinned build itself.
if [ "${SB_KIT_PYTHON:-0}" = 1 ]; then
  PYTMP=$(mktemp -d)
  trap 'rm -rf "${PYTMP:?}"' EXIT
  bash ../scripts/install/fetch-python.sh "$PYTMP" mac-arm64 mac-x86_64
  rsync -a --delete "$PYTMP/" $H:$REMOTE/kit/python/
  rm -rf "$PYTMP"
  trap - EXIT
else
  ssh -q $H "rm -rf $REMOTE/kit/python"
fi
sb_host_opt SB_MAC_EASY || true  # (remote/easy.sh: on unless this is 0)
EASY=1; [ "${SB_MAC_EASY:-1}" != 0 ] || EASY=0
ssh -q $H "SB_MAC_EASY=$EASY SB_MAC_EASY_UNTIL='${SB_MAC_EASY_UNTIL:-}' SHADERS=${SHADERS:-auto} SB_BUILD='${SB_BUILD:-}' SB_UPDATE_PUBKEY='$SB_UPDATE_PUBKEY' SB_UPDATE_FEED='$SB_UPDATE_FEED' SB_RELAY_DEFAULT='$SB_RELAY_DEFAULT' bash $REMOTE/scripts/remote/mac-build.sh"
mkdir -p dist
scp -q $H:$REMOTE/dist/Switchboard-mac.zip $H:$REMOTE/dist/Switchboard-mac.zip.build dist/
scp -q $H:$REMOTE/dist/switchboard-node-mac dist/switchboard-node-mac
scp -q $H:$REMOTE/dist/switchboard-hub-mac dist/switchboard-hub-mac
rsync -a $H:$REMOTE/dist/symbols/ dist/symbols/
ls -l dist/Switchboard-mac.zip
