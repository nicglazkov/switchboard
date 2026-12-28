#!/usr/bin/env bash
# Called on the native Linux builder with the same staging tree as the archive.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$1" in x86_64) arch=amd64 ;; arm64) arch=arm64 ;; *) exit 2 ;; esac
version=$2
build=$3
pkg=${4:-dist/pkg}
[[ "$version" =~ ^[0-9][0-9.]+$ && "$build" =~ ^[0-9]+$ ]] || exit 2
root=$(mktemp -d dist/deb.XXXXXXXX)
trap 'rm -rf -- "$root"' EXIT
install -d "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib/switchboard"
chmod 755 "$root"
install -m755 "$pkg"/Switchboard "$root/usr/lib/switchboard/Switchboard"
cp -a "$pkg"/server-kit "$root/usr/lib/switchboard/"
chmod -R a+rX,go-w "$root/usr/lib/switchboard/server-kit"
ln -s ../lib/switchboard/Switchboard "$root/usr/bin/switchboard-app"
install -Dm644 "$pkg"/switchboard.desktop "$root/usr/share/applications/switchboard.desktop"
install -Dm644 "$pkg"/switchboard.png "$root/usr/share/icons/hicolor/512x512/apps/switchboard.png"
install -Dm644 "$pkg"/THIRD-PARTY-NOTICES.txt "$root/usr/share/doc/switchboard/copyright"
cat > "$root/DEBIAN/control" <<META
Package: switchboard
Version: $version-$build
Architecture: $arch
Section: utils
Priority: optional
Maintainer: Switchboard <82780940+nicglazkov@users.noreply.github.com>
Depends: libc6, libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, libxcb1, libfontconfig1, libfreetype6, libvulkan1, libsecret-tools, libglib2.0-bin
Recommends: xdg-desktop-portal, xdg-desktop-portal-gtk, mesa-vulkan-drivers, upower
Description: Manage agent chats across your computers
META
package="dist/Switchboard-linux-$1.deb"
dpkg-deb --root-owner-group --build "$root" "$package"
# Check the actual package, including the helper and hub, without installing or launching it.
[[ "$(dpkg-deb -f "$package" Architecture)" = "$arch" ]]
[[ "$(dpkg-deb -f "$package" Version)" = "$version-$build" ]]
dpkg-deb -x "$package" "$root/check"
program="$root/check/usr/lib/switchboard"
[[ "$(readlink "$root/check/usr/bin/switchboard-app")" = ../lib/switchboard/Switchboard ]]
for binary in "$program/Switchboard" "$program/server-kit/native/dist/"switchboard-{hub,node}-linux; do
  [[ -x "$binary" ]]
  machine=$(LC_ALL=C readelf -h "$binary" | awk '/Machine:/ {print $NF}')
  case "$arch/$machine" in amd64/X86-64|arm64/AArch64) ;; *) echo "Wrong architecture in $binary" >&2; exit 1 ;; esac
done
