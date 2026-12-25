#!/usr/bin/env bash
# Install or update the Switchboard server on the server host as a systemd user service.
# Hosts come from build-hosts.env (SB_SERVER_HOST, SB_SERVER_URL; see native/scripts/hosts.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
. native/scripts/hosts.sh
. native/scripts/remote-dir.sh
sb_hosts SB_SERVER_HOST SB_SERVER_URL
H=$SB_SERVER_HOST
URL=${SB_SERVER_URL%/}
# The server runs what is copied here, so say what that is, and don't copy half-finished work by accident.
CHANGED=$(git status --porcelain)
echo "deploy-server: copying $(git rev-parse --abbrev-ref HEAD) $(git log -1 --format='%h "%s"') to ~/switchboard on $H" >&2
if [ -n "$CHANGED" ]; then
  echo "Changes that aren't committed:" >&2
  printf '%s\n' "$CHANGED" | sed -n 1,20p >&2
  if [ "${SB_ALLOW_UNSAVED:-0}" != 1 ]; then
    echo "Nothing was copied. Commit them, or set SB_ALLOW_UNSAVED=1 to copy them too." >&2
    exit 1
  fi
fi
# A server installed from a release updates from the apps. This would point its service back at a copied folder,
# which can't. --force does it anyway.
if [ "${1:-}" != --force ] && ssh $H 'grep -qs "share/switchboard/app/server/server.py" ~/.config/systemd/user/switchboard.service'; then
  echo "deploy-server: that server was installed from a release, so update it from the app. --force replaces it with this copy." >&2
  exit 1
fi
# The copy has no .git, so it is told which version its files are (serverctl.py checks them against this).
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' native/Cargo.toml | head -n 1)
COMMIT=$(git rev-parse --short HEAD 2>/dev/null || true)
[ -z "$(git status --porcelain -- server agent 2>/dev/null)" ] || COMMIT=""  # not that commit's files
CODE=$(python3 -B server/serverctl.py codeprint .)
sb_dir_mark "$H" switchboard || exit 1
rsync -a --delete --exclude "/$SB_DIR_MARK" --exclude target --exclude dist --exclude .claude --exclude .git --exclude .superpowers --exclude tests --exclude docs ./ $H:~/switchboard/
# (after the copy: its --delete would take this file away)
printf '%s\ncode %s\n' "$VERSION${COMMIT:+ ($COMMIT)}" "$CODE" | ssh $H 'cat > ~/switchboard/VERSION'
ssh $H 'set -e; mkdir -p ~/.config/systemd/user; cp ~/switchboard/server/switchboard.service ~/.config/systemd/user/
systemctl --user stop sb-trial 2>/dev/null || true
systemctl --user daemon-reload; systemctl --user enable --now switchboard >/dev/null 2>&1; systemctl --user restart switchboard
sleep 3; systemctl --user is-active switchboard; curl -sf '"'$URL'"'/api/summary >/dev/null && echo "serving at '"$URL"'"'
