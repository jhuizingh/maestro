#!/usr/bin/env bash
# baton — is the baton-hook binary installed, and the right version? (baton:doctor)
#
#   hook-binary.sh check     JSON: {status, path, version, plugin_version, detail, install, pin}
#   hook-binary.sh install   run the install command `check` names
#   hook-binary.sh repo      the git repo the install builds from
#   hook-binary.sh install-cmd [crate]   the pinned install command for a crate of this repo
#                                        (default baton-hook; fermata-check.sh asks for fermata)
#   hook-binary.sh pin       where that command pins to (one line, as `check`'s `pin`)
#
# The binary is found as hooks/run finds it: $BATON_HOOK_BIN, ~/.cargo/bin/baton-hook, then PATH.
#
# status:
#   ok     installed, at the plugin's version
#   warn   installed at another version of the same major (works; reinstall to match)
#   fail   missing, or at another major: baton's hooks are off (this plugin's hooks.json and a kiro
#          install's ~/.kiro/hooks/baton.json both run hooks/run, which fails open without it)
#
# The install builds from the marketplace this plugin came from (its GitHub repo in Claude Code's
# install record), or $BATON_HOOK_REPO, at the commit this plugin was installed from: the
# gitCommitSha of the installed_plugins.json entry whose installPath is this plugin's root (or
# $BATON_HOOK_REV). Without --rev cargo builds the repo's main HEAD, which is ahead of an installed
# plugin as soon as anything lands, so "reinstall to match" could never converge. With no recorded
# commit (a dev clone, a kiro install) it falls back to main HEAD and `check` says so in `pin`.
# --force makes a reinstall replace a binary of another version, downgrades included.

set -uo pipefail

BATON="$(cd -P "$(dirname "$0")/.." && pwd)"
_die() { echo "hook-binary: $*" >&2; exit 1; }

_find() {
  local b
  for b in "${BATON_HOOK_BIN:-}" "$HOME/.cargo/bin/baton-hook" "$(command -v baton-hook 2>/dev/null)"; do
    [ -n "$b" ] && [ -x "$b" ] && { printf '%s\n' "$b"; return 0; }
  done
  return 1
}

_repo() {
  [ -n "${BATON_HOOK_REPO:-}" ] && { printf '%s\n' "$BATON_HOOK_REPO"; return; }
  local r
  r="$(jq -r '.maestro.source | select(.source == "github") | .repo // empty' \
    "${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins/known_marketplaces.json" 2>/dev/null)"
  printf 'https://github.com/%s\n' "${r:-jhuizingh/maestro}"
}

# The commit this plugin was installed from, or nothing. Only a hex sha: it goes into a command.
_hex() { case "$1" in ''|*[!0-9a-f]*) return 1 ;; esac; [ "${#1}" -ge 7 ] && [ "${#1}" -le 40 ]; }
_rev() {
  [ -n "${BATON_HOOK_REV:-}" ] && { _hex "$BATON_HOOK_REV" && printf '%s\n' "$BATON_HOOK_REV"; return 0; }
  local f="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins/installed_plugins.json" p rp sha
  [ -r "$f" ] || return 0
  jq -r '.plugins["baton@maestro"] // [] | .[] | [(.installPath // ""), (.gitCommitSha // "")] | @tsv' \
    "$f" 2>/dev/null | while IFS="$(printf '\t')" read -r p sha; do
    [ -n "$p" ] && _hex "$sha" && [ -d "$p" ] || continue
    rp="$(cd -P "$p" 2>/dev/null && pwd)" || continue
    [ "$rp" = "$BATON" ] && { printf '%s\n' "$sha"; break; }
  done
}

_install_cmd() {
  local rev; rev="$(_rev)"
  printf 'cargo install --locked --force --git %s%s %s\n' "$(_repo)" "${rev:+ --rev $rev}" "${1:-baton-hook}"
}

# Where the install pins to, for `check`'s `pin` field.
_pin() {
  local rev; rev="$(_rev)"
  if [ -n "$rev" ]; then printf 'the commit this plugin was installed from (%s)\n' "$rev"
  else printf 'no installed commit recorded for this plugin: builds the repo'"'"'s main HEAD, which may be a newer version\n'; fi
}

case "${1:-}" in
  check)
    WANT="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"
    BIN="$(_find)" || BIN=""
    HAVE=""; [ -n "$BIN" ] && HAVE="$("$BIN" --version 2>/dev/null | awk '{print $2}')"
    if [ -z "$BIN" ]; then
      STATUS=fail; DETAIL="not installed: baton's hooks are off (the guards allow everything)"
    elif [ -z "$HAVE" ]; then
      STATUS=fail; DETAIL="$BIN does not report a version"
    elif [ "$HAVE" = "$WANT" ]; then
      STATUS=ok; DETAIL="baton-hook $HAVE → $BIN"
    elif [ "${HAVE%%.*}" = "${WANT%%.*}" ]; then
      STATUS=warn; DETAIL="baton-hook $HAVE, plugin $WANT: works, but reinstall to match"
    else
      STATUS=fail; DETAIL="baton-hook $HAVE does not support plugin $WANT (another major): baton's hooks are off"
    fi
    jq -cn --arg s "$STATUS" --arg p "$BIN" --arg v "$HAVE" --arg w "$WANT" \
      --arg d "$DETAIL" --arg i "$(_install_cmd)" --arg pin "$(_pin)" \
      '{status:$s, path:$p, version:$v, plugin_version:$w, detail:$d, install:$i, pin:$pin}'
    ;;
  install)
    command -v cargo >/dev/null 2>&1 || _die "cargo is not installed (https://rustup.rs); baton-hook needs Rust 1.91+"
    CMD="$(_install_cmd)"
    [ -n "$(_rev)" ] || echo "hook-binary: $(_pin)" >&2
    echo "+ $CMD" >&2
    # shellcheck disable=SC2086
    $CMD
    ;;
  repo) _repo ;;
  install-cmd)
    case "${2:-baton-hook}" in baton-hook|fermata) _install_cmd "${2:-baton-hook}" ;;
      *) _die "install-cmd: unknown crate '$2' (baton-hook, fermata)" ;; esac ;;
  pin) _pin ;;
  -h|--help) sed -n '2,30p' "$0" ;;
  *) _die "usage: hook-binary.sh check|install|repo|install-cmd [crate]|pin" ;;
esac
