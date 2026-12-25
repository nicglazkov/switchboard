#!/usr/bin/env bash
# Looks up every Rust library in Cargo.lock in the public list of known problems (rustsec.org) and fails on a new one.
# What is known and has to wait is in native/deny.toml, with the reason.
#   native/scripts/check-libraries.sh
# Uses cargo-deny (CARGO_DENY=/path/to/cargo-deny, or the one on PATH). On 64-bit Linux it fetches this version when
# there is none, into target/. Elsewhere: cargo install --locked cargo-deny
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=0.22.3
SHA=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
DENY=${CARGO_DENY:-$(command -v cargo-deny || true)}

if [ -z "$DENY" ]; then
  [ "$(uname -sm)" = "Linux x86_64" ] || { echo "Needs cargo-deny: cargo install --locked cargo-deny" >&2; exit 2; }
  NAME=cargo-deny-$VERSION-x86_64-unknown-linux-musl
  DENY=target/tools/$NAME/cargo-deny
  if [ ! -x "$DENY" ]; then
    mkdir -p target/tools
    TMP=$(mktemp -d target/tools/get.XXXXXX)
    trap 'rm -rf "$TMP"' EXIT
    curl -fsSL --retry 3 -o "$TMP/a.tar.gz" "https://github.com/EmbarkStudios/cargo-deny/releases/download/$VERSION/$NAME.tar.gz"
    echo "$SHA  $TMP/a.tar.gz" | sha256sum -c --quiet -
    tar -xzf "$TMP/a.tar.gz" -C "$TMP"
    rm -rf "target/tools/$NAME"
    mv "$TMP/$NAME" target/tools/
  fi
fi
"$DENY" --locked --all-features check advisories
