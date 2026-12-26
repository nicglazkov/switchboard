#!/usr/bin/env bash
# Build the Linux x86_64 binary on the Linux host (SB_LINUX_HOST, see hosts.sh) and bring it back.
#   native/scripts/build-linux.sh
# Output: native/dist/Switchboard-linux-x86_64          plain binary (curl, chmod +x, run)
#         native/dist/Switchboard-linux-x86_64.tar.gz   binary + .desktop + icon + license notices + server kit, for a
#                                                       launcher entry
#         native/dist/symbols/<version>-<build>/         *.debug files for crash backtraces, not shipped
# Runtime needs Vulkan (mesa or vendor driver), libxkbcommon, and X11 or Wayland.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/hosts.sh
. scripts/remote-dir.sh
sb_hosts SB_LINUX_HOST
H=$SB_LINUX_HOST
sb_update_env
REMOTE=${SB_REMOTE:-switchboard-native-build}

sb_take_dir "$H" "$REMOTE" SB_REMOTE
rsync -a --delete --exclude "/$SB_DIR_MARK" --exclude target --exclude dist --exclude kit ./ ../branding.toml $H:$REMOTE/
# What the tar.gz's server kit is made of (scripts/server-kit.sh), in the repository's layout.
ssh -q $H "mkdir -p $REMOTE/kit/agent $REMOTE/kit/scripts $REMOTE/kit/native/crates/sb-core/src/term"
rsync -a --delete --exclude __pycache__ ../server $H:$REMOTE/kit/
rsync -a ../agent/sb.py $H:$REMOTE/kit/agent/
rsync -a crates/sb-core/src/term/schemes.json $H:$REMOTE/kit/native/crates/sb-core/src/term/
rsync -a --delete --exclude __pycache__ ../scripts/install $H:$REMOTE/kit/scripts/
# Switchboard's own Python in the kit, when asked for (SB_KIT_PYTHON=1): fetch-python.sh checks each download against
# its pinned SHA-256. Without it the installer uses the computer's own Python, or downloads the pinned build itself.
if [ "${SB_KIT_PYTHON:-0}" = 1 ]; then
  PYTMP=$(mktemp -d)
  bash ../scripts/install/fetch-python.sh "$PYTMP" linux-x86_64
  rsync -a --delete "$PYTMP/" $H:$REMOTE/kit/python/
  rm -rf "$PYTMP"
else
  ssh -q $H "rm -rf $REMOTE/kit/python"
fi
ssh -q $H "SB_BUILD='${SB_BUILD:-}' SB_UPDATE_PUBKEY='$SB_UPDATE_PUBKEY' SB_UPDATE_FEED='$SB_UPDATE_FEED' SB_RELAY_DEFAULT='$SB_RELAY_DEFAULT' bash $REMOTE/scripts/remote/linux-build.sh"
mkdir -p dist
scp -q $H:$REMOTE/dist/Switchboard-linux-x86_64 $H:$REMOTE/dist/Switchboard-linux-x86_64.build $H:$REMOTE/dist/Switchboard-linux-x86_64.tar.gz $H:$REMOTE/dist/switchboard-node-linux $H:$REMOTE/dist/switchboard-hub-linux dist/
rsync -a $H:$REMOTE/dist/symbols/ dist/symbols/
chmod +x dist/Switchboard-linux-x86_64 dist/switchboard-node-linux dist/switchboard-hub-linux
ls -l dist/Switchboard-linux-x86_64 dist/Switchboard-linux-x86_64.tar.gz
