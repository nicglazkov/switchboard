# The one check for a folder on another computer that a script is about to empty (rsync --delete). Plain sh, sourced:
#   . scripts/remote-dir.sh
#   sb_take_dir "$H" "$REMOTE" SB_REMOTE    # says why and exits when it isn't safe; makes the folder when it is new
#   rsync -a --delete --exclude "/$SB_DIR_MARK" ...      # (so the marker stays)
# A folder is only emptied when it is new, empty, or has the marker file these scripts put there. The name must be
# one for build folders: src/<name>, switchboard-<name> or sb-<name>, under the home folder there.
SB_DIR_MARK=.switchboard-build

# The name alone, before anything reaches the other computer.  $1 = the folder, $2 = the setting it came from
sb_dir_name() {
  case "/$1/" in *//*|*/./*|*/../*|*[!A-Za-z0-9._/-]*) ;; *)
    case "$1" in src/-*) ;; src/?*|switchboard-?*|sb-?*) return 0 ;; esac ;;
  esac
  echo "${2:-the build folder} is '$1'. It must be src/<name>, switchboard-<name> or sb-<name>, without a '/' at either end. Nothing was changed." >&2
  return 1
}

# The folder itself, over ssh.  $1 = host, $2 = the folder (a name that was checked, or one the script itself fixes)
sb_dir_mark() {
  ssh -q "$1" "sh -s -- '$2' '$SB_DIR_MARK'" <<'REMOTE' || { echo "Nothing was changed in ~/$2 on $1." >&2; return 1; }
d=$1 mark=$2
no() { echo "~/$d $*" >&2; exit 3; }
[ -n "$d" ] && [ -n "$HOME" ] && cd "$HOME" || no "could not be checked"
home=$(pwd -P)
part=$d
while :; do
  [ ! -L "$part" ] || no "uses a link to another folder."
  case "$part" in */*) part=${part%/*} ;; *) break ;; esac
done
[ ! -L "$d/$mark" ] || no "has a linked marker."
if [ -e "$d" ]; then
  [ -d "$d" ] || no "is a file."
  real=$(cd "$d" && pwd -P) || no "could not be opened."
  [ "$real" != / ] || no "is the whole disk."
  case "$home/" in "$real"/*) no "is the home folder, or holds it." ;; esac
  if [ ! -f "$d/$mark" ]; then
    has=$(ls -A "$d") || no "could not be read."
    [ -z "$has" ] || no "has files in it and no $mark file, so these scripts may not have made it. If it is an old build folder with nothing else in it, run this there first: touch ~/$d/$mark"
  fi
fi
mkdir -p "$d" && [ -d "$d" ] || no "could not be made."
[ -f "$d/$mark" ] || echo "Switchboard's build scripts made this folder and empty it on every run." > "$d/$mark" || no "could not be written to."
REMOTE
}

sb_take_dir() {  # $1 = host, $2 = the folder, $3 = the setting it came from
  sb_dir_name "$2" "${3:-}" && sb_dir_mark "$1" "$2" || exit 1
}
