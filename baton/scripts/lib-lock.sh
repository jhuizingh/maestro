# Sourced, never run. A lock that is a directory holding its owner's pid in `pid`.
#
# _lock_take <dir>: take the lock, exit 0; held by someone else, exit 1. Release it with `rm -rf`.
#
# mkdir's exit status alone does not say who won: uutils coreutils (Ubuntu 25.10 and later) can
# report success to two processes racing on one directory. The pid file, created with the shell's
# noclobber (O_EXCL), has exactly one creator.
_lock_take() {
  mkdir "$1" 2>/dev/null || return 1
  ( set -C; printf '%s\n' "$$" >"$1/pid" ) 2>/dev/null
}
