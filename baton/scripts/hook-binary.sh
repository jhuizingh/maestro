#!/usr/bin/env bash
# baton — is the baton-hook binary installed, and the right version? (baton:doctor)
#
#   hook-binary.sh check     JSON: {status, path, version, plugin_version, detail, install, pin}
#   hook-binary.sh install   run the install command `check` names
#   hook-binary.sh repo      the git repo the install builds from
#   hook-binary.sh install-cmd [crate]   the pinned install command for a crate of this repo
#                                        (default baton-hook; fermata-check.sh asks for fermata)
#   hook-binary.sh pin       where that command pins to (one line, as `check`'s `pin`)
#   hook-binary.sh pinned-version <crate>   the crate's version at that pin (Cargo.toml read from
#                                        the marketplace clone at the installed commit); empty when
#                                        no commit is recorded or the clone does not have it
#   hook-binary.sh drift     JSON: {behind: [{crate, have, want}], command, pin, line}: which of
#                            baton-hook and fermata are behind this plugin, and ONE install command
#                            that rebuilds just those at the pin ("" when none is behind)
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

_install_cmd() { # [crate...] (default baton-hook)
  local rev; rev="$(_rev)"
  [ "$#" -gt 0 ] || set -- baton-hook
  printf 'cargo install --locked --force --git %s%s %s\n' "$(_repo)" "${rev:+ --rev $rev}" "$*"
}

# The marketplace clone the plugin came from (Claude Code's record), or $BATON_PIN_SRC.
_src() {
  [ -n "${BATON_PIN_SRC:-}" ] && { printf '%s\n' "$BATON_PIN_SRC"; return; }
  jq -r '.maestro.installLocation // empty' \
    "${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins/known_marketplaces.json" 2>/dev/null
}

# A crate's [package] version at the pinned commit, or nothing: no pin, no clone, or a clone that
# lacks the commit. The plugin cache holds only baton/, so the clone is the one place to read it.
_pinned_version() {
  local rev src; rev="$(_rev)"; [ -n "$rev" ] || return 0
  src="$(_src)"; [ -n "$src" ] && [ -d "$src" ] || return 0
  git -C "$src" show "$rev:$1/Cargo.toml" 2>/dev/null | awk -F'"' '
    /^\[package\]/ { p = 1; next } /^\[/ { p = 0 }
    p && $1 ~ /^version[ \t]*=/ { print $2; exit }'
}

# 0 when $1 >= $2 (numeric dotted versions; anything after a '-' is ignored).
_ge() {
  awk -v a="${1%%-*}" -v b="${2%%-*}" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, "."); k = (n > m ? n : m)
    for (i = 1; i <= k; i++) { if ((x[i] + 0) > (y[i] + 0)) exit 0; if ((x[i] + 0) < (y[i] + 0)) exit 1 }
    exit 0 }'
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
  pinned-version)
    case "${2:-}" in baton-hook|fermata) _pinned_version "$2" ;;
      *) _die "pinned-version: unknown crate '${2:-}' (baton-hook, fermata)" ;; esac ;;
  drift)
    # baton-hook is behind when missing, versionless, older than the plugin, or on another major
    # (its hooks are off then, so rebuilding at the pin is the fix even for a newer major). A newer
    # binary of the same major is not behind: `check` still warns, but a rebuild would downgrade.
    # fermata is optional: only an installed one can be behind (fermata-check.sh's `behind`).
    HB="$("$0" check)"
    HAVE="$(jq -r .version <<<"$HB")"; WANT="$(jq -r .plugin_version <<<"$HB")"
    BEHIND='[]'
    if [ -z "$HAVE" ] || [ "${HAVE%%.*}" != "${WANT%%.*}" ] || ! _ge "$HAVE" "$WANT"; then
      BEHIND="$(jq -c --arg h "$HAVE" --arg w "$WANT" '. + [{crate: "baton-hook", have: $h, want: $w}]' <<<"$BEHIND")"
    fi
    FC="$("$(dirname "$0")/fermata-check.sh" 2>/dev/null)" || FC='{"checks":[]}'
    BEHIND="$(jq -c --argjson fc "$FC" '. + [$fc.checks[] | select(.behind == true)
      | {crate: "fermata", have: (.version // ""), want: (.want // "")}]' <<<"$BEHIND")"
    CRATES="$(jq -r '[.[].crate] | join(" ")' <<<"$BEHIND")"
    CMD=""
    # shellcheck disable=SC2086
    [ -n "$CRATES" ] && CMD="$(_install_cmd $CRATES)"
    jq -cn --argjson b "$BEHIND" --arg c "$CMD" --arg pin "$(_pin)" '{behind: $b, command: $c, pin: $pin,
      line: ($b | map("\(.crate) \(if .have == "" then "(none)" else .have end) → \(if .want == "" then "newer" else .want end)") | join(", "))}'
    ;;
  -h|--help) sed -n '2,36p' "$0" ;;
  *) _die "usage: hook-binary.sh check|install|repo|install-cmd [crate]|pin|pinned-version <crate>|drift" ;;
esac
