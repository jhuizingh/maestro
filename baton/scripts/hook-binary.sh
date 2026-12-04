#!/usr/bin/env bash
# baton — is the baton-hook binary installed, and the right version? (baton:doctor)
#
#   hook-binary.sh check     JSON: {status, path, version, plugin_version, detail, install}
#   hook-binary.sh install   run the install command `check` names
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
# install record), or $BATON_HOOK_REPO.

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

_install_cmd() { printf 'cargo install --locked --git %s baton-hook\n' "$(_repo)"; }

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
      --arg d "$DETAIL" --arg i "$(_install_cmd)" \
      '{status:$s, path:$p, version:$v, plugin_version:$w, detail:$d, install:$i}'
    ;;
  install)
    command -v cargo >/dev/null 2>&1 || _die "cargo is not installed (https://rustup.rs); baton-hook needs Rust 1.91+"
    CMD="$(_install_cmd)"
    echo "+ $CMD" >&2
    # shellcheck disable=SC2086
    $CMD
    ;;
  -h|--help) sed -n '2,20p' "$0" ;;
  *) _die "usage: hook-binary.sh check|install" ;;
esac
