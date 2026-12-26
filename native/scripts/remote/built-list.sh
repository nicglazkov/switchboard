# Sourced by mac-dmg.sh on the Mac build host. A release is built once, unsigned, and approved. These two keep what was
# built, and take exactly that out again to sign it, so nothing is built a second time (docs/rebuild.md, Releasing).

# Every file in a folder with its SHA-256, and every link with where it points.
built_list() {
  ( cd "$1" && { find . -type f -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256
    find . -type l | LC_ALL=C sort | while IFS= read -r l; do printf 'link  %s  %s\n' "$l" "$(readlink "$l")"; done; } )
}

# save_built DIST NAME...: keeps a copy of each in DIST/unsigned, and lists them in DIST/unsigned.sha256.
save_built() {
  local d=$1 n; shift
  rm -rf "${d:?}/unsigned"; mkdir -p "$d/unsigned"
  for n in "$@"; do cp -Rp "$d/$n" "$d/unsigned/"; done
  built_list "$d/unsigned" >"$d/unsigned.sha256"
}

# take_built DIST: puts them back in DIST, if they are what DIST/approved.sha256 lists.
take_built() {
  local d=$1 p
  if [ ! -d "$d/unsigned" ] || [ ! -s "$d/approved.sha256" ] || ! built_list "$d/unsigned" | cmp -s - "$d/approved.sha256"; then
    echo "SB_BUILT_GONE: the files that were built are not here any more, or they changed" >&2
    return 1
  fi
  for p in "$d"/unsigned/*; do rm -rf "${d:?}/$(basename "$p")"; cp -Rp "$p" "$d/"; done
}
