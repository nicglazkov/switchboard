#!/usr/bin/env bash
# Runs ON the Linux build host (called by scripts/build-linux.sh). Builds the app, the node and the hub, splits their
# debug symbols off to dist/symbols/<version>-<build>/, and packs dist/Switchboard-linux-${arch}.tar.gz with the server
# kit. Reads SB_BUILD, SB_UPDATE_PUBKEY, SB_UPDATE_FEED and SB_RELAY_DEFAULT.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/../.."  # the native/ copy build-linux.sh synced (SB_REMOTE picks which)
SB_BUILD="${SB_BUILD:-$(date -u +%Y%m%d%H%M%S)}"
export SB_BUILD
export CARGO_TARGET_DIR="$PWD/target"  # the retained folder read by objcopy below
case "$(uname -m)" in x86_64) arch=x86_64 ;; aarch64|arm64) arch=arm64 ;; *) exit 2 ;; esac
[[ "$arch" = "${SB_LINUX_ARCH:-$arch}" ]] || { echo "Use a native $SB_LINUX_ARCH builder" >&2; exit 2; }
start=$(date +%s)
. scripts/clean-paths.sh  # no local folders in the programs
clean_paths
clean_c_paths "$(rustc -vV | sed -n 's/^host: //p')"
# Keep the line tables in the binary for objcopy to split off below (Cargo.toml's release profile says why).
CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=off CARGO_PROFILE_RELEASE_STRIP=none \
  cargo build --config target/clean-paths.toml --release --locked -q -p sb-desktop -p sb-node -p sb-hub
secs=$(( $(date +%s) - start ))
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
SYM=dist/symbols/$VER-$SB_BUILD
mkdir -p "$SYM"
pkg=$(mktemp -d dist/pkg.XXXXXXXX)
trap 'rm -rf -- "${pkg:?}"' EXIT
trap 'exit 1' HUP INT TERM
# Symbols to SYM/<name>.debug; the shipped copy is stripped and points at it by name (gnu-debuglink).
for b in Switchboard switchboard-node; do
  objcopy --only-keep-debug "target/release/$b" "$SYM/$b.debug"
  objcopy --strip-all --add-gnu-debuglink="$SYM/$b.debug" "target/release/$b" "dist/$b.stripped"
done
mv dist/Switchboard.stripped dist/Switchboard-linux-${arch}
echo "$SB_BUILD" > dist/Switchboard-linux-${arch}.build
mv dist/switchboard-node.stripped dist/switchboard-node-linux
cp dist/Switchboard-linux-${arch} "$pkg"/Switchboard
cp packaging/linux/switchboard.desktop packaging/linux/switchboard.png packaging/THIRD-PARTY-NOTICES.txt "$pkg"/
# The server kit beside the program, for "Run the server on this computer" (sb-core/src/hostsetup.rs). build-linux.sh
# syncs its sources to kit/; in a whole checkout they are one folder up.
strip -o dist/switchboard-hub-linux target/release/switchboard-hub
KIT_SRC=kit
[ -f kit/server/server.py ] || KIT_SRC=..
bash scripts/server-kit.sh "$KIT_SRC" "$pkg"/server-kit dist/switchboard-hub-linux dist/switchboard-node-linux
# (without the build account's name as the owner of the files)
tar --owner=0 --group=0 --numeric-owner -czf dist/Switchboard-linux-${arch}.tar.gz -C "$pkg" \
  Switchboard switchboard.desktop switchboard.png THIRD-PARTY-NOTICES.txt server-kit
bash scripts/linux-deb.sh "$arch" "$VER" "$SB_BUILD" "$pkg"
python3 scripts/artifact_paths.py dist/Switchboard-linux-${arch} dist/Switchboard-linux-${arch}.tar.gz \
  dist/switchboard-node-linux dist/switchboard-hub-linux
echo "symbols: $SYM ($(du -sk "$SYM" | cut -f1) KB)"
echo "linux: build=${secs}s binary=$(stat -c %s dist/Switchboard-linux-${arch}) bytes tar.gz=$(stat -c %s dist/Switchboard-linux-${arch}.tar.gz) bytes"
