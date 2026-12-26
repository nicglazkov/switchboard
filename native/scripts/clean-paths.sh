# Keeps the build computer's folders out of the programs people download. rustc writes the full path of every source
# file into a program (a crash report names them), and those paths start with somebody's home folder. This makes it
# write these instead, so a crash report still says which file and line:
#   /cargo/...        a crate from crates.io (cargo's own folder)
#   /switchboard/...  Switchboard's sources (the native/ folder) and what the build made from them
#   /rust/...         the Rust toolchain
#   /build/...        anything else under the home folder
# Sourced on the build computer, in native/, by every script that builds something to hand out:
#   . scripts/clean-paths.sh; clean_paths
#   cargo build --config target/clean-paths.toml --release ...
# It goes to cargo as a config file and not as RUSTFLAGS: RUSTFLAGS would switch off the flags in .cargo/config.toml.
# windows-build.ps1 does the same for Windows. scripts/artifact_paths.py checks the finished files.

# Prints "path" and "path as the system resolves it", one per line.
_both() { printf '%s\n' "$1"; (cd "$1" 2>/dev/null && pwd -P) || true; }

clean_paths() {
  local dir name cfg=target/clean-paths.toml
  unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
  mkdir -p target
  {
    echo "[target.'cfg(all())']"
    echo "rustflags = ["
    # The last match wins, so the home folder comes first and what is in it after.
    for dir in "$HOME=/build" "$(rustc --print sysroot)=/rust" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$PWD=/switchboard" \
      "${CARGO_TARGET_DIR:-$PWD/target}=/switchboard/target"; do
      name=${dir##*=}; dir=${dir%=*}
      _both "$dir" | sort -u | while IFS= read -r dir; do
        case "$dir" in *"'"*) echo "clean-paths: a folder with ' in its name can't be used for a release build" >&2; exit 1 ;; esac
        echo "  '--remap-path-prefix=$dir=$name',"
      done || return 1
    done
    echo "]"
  } >"$cfg.new"
  mv "$cfg.new" "$cfg"
}

# The same for the C and assembly code in a few crates, for these targets: the C compiler writes the paths into its own
# debug details. Only the iPhone library needs it. It is handed over as it is, with those details in it, where a
# program is linked first and leaves them behind. The cc crate reads CFLAGS_<target>.
clean_c_paths() {
  local dir name map= t var
  for dir in "$HOME=/build" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$PWD=/switchboard"; do
    name=${dir##*=}; dir=${dir%=*}
    # (cc splits the flags at spaces)
    case "$dir" in *[[:space:]]*) echo "clean-paths: a folder with a space in its name can't be used for this build" >&2; return 1 ;; esac
    while IFS= read -r dir; do map="$map -ffile-prefix-map=$dir=$name"; done < <(_both "$dir" | sort -u)
  done
  for t in "$@"; do
    var=CFLAGS_${t//-/_}
    export "$var=${!var:-}$map"
  done
}

# On a Mac, Apple's shader compiler writes the path of the build folder into the app and has no such option. So cargo
# gets the build folder under another name, one with nobody's name in it: a link in /Users/Shared/ to the same target/.
# Call it before clean_paths.
neutral_target() {
  local root=${SB_NEUTRAL_ROOT:-/Users/Shared/switchboard-build} link
  mkdir -p target "$root"
  # (anyone on the computer can write in /Users/Shared/, so the folder has to be ours alone)
  [ -O "$root" ] && [ ! -L "$root" ] || { echo "clean-paths: $root belongs to another account" >&2; return 1; }
  chmod 700 "$root"
  # One link for each working copy, named by a number.
  link=$root/$(pwd -P | cksum | cut -d ' ' -f 1)
  ln -sfn "$(pwd -P)/target" "$link"
  export CARGO_TARGET_DIR=$link
}
