#!/usr/bin/env bash
# baton — the forge seam. ONE dispatch point; the forge (GitHub, later GitLab) is chosen here and
# nowhere else.
#
#   forge.sh [--context <file|->] [--type <name>] <verb> [args...]
#
# No skill or script may call `gh` (or `glab`) directly: only scripts/forge/<type>.sh does, and
# scripts/test-forge.sh enforces it. The contract (verbs, the change object, exit statuses, what a
# backend implements) is references/forge.md. This header covers only what dispatching does.
#
# BACKEND SELECTION, in order:
#   1. --type <name>          explicit
#   2. .integration.forge     from the resolved context
#   3. github                 the default, so a context with no `integration` block is unchanged
#
# The backend is scripts/forge/<type>.sh, run as its own process with BATON_FORGE_TYPE,
# BATON_FORGE_CONFIG (the context's block named after the type, e.g. `.github`, as JSON) and
# BATON_ROOT exported.
#
# EXIT STATUS: 0 ok; 1 usage, unreadable context, missing backend, or a rejected write; 3 no such
# change; 4 this backend does not support the verb; 5 the forge could not be asked; 6 the
# backend's tool is not installed.
#
# Requires: jq.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BACKEND_DIR="$HERE/forge"
DEFAULT_TYPE=github

CTX_SRC=""
TYPE=""

_die() { echo "forge: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --context) [ $# -ge 2 ] || _die "option '$1' needs a value"; CTX_SRC="$2"; shift 2 ;;
    --type)    [ $# -ge 2 ] || _die "option '$1' needs a value"; TYPE="$2";    shift 2 ;;
    -h|--help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --) shift; break ;;
    -*) _die "unknown option '$1'" ;;
    *) break ;;
  esac
done

[ $# -ge 1 ] || _die "no verb given (try --help, or see references/forge.md)"
command -v jq >/dev/null 2>&1 || _die "jq is not installed"

# --- the context: strict when given, tolerant when resolved ------------------------------------
CTX=""
if [ -n "$CTX_SRC" ]; then
  if [ "$CTX_SRC" = - ]; then CTX="$(cat)"
  else
    [ -r "$CTX_SRC" ] || _die "context file '$CTX_SRC' is not readable"
    CTX="$(cat "$CTX_SRC")"
  fi
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"$CTX" || _die "context from '$CTX_SRC' is not a JSON object"
elif [ -x "$HERE/resolve-context.sh" ]; then
  # No context resolves outside a registered workspace; that is the default forge, not an error.
  # Resolved even with --type, because the backend's settings (github.host) live in it.
  CTX="$("$HERE/resolve-context.sh" 2>/dev/null)" || CTX=""
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"$CTX" || CTX=""
fi

if [ -n "$CTX" ] && [ -z "$TYPE" ]; then
  TYPE="$(jq -r '.integration.forge // empty | strings' <<<"$CTX")"
fi
[ -n "$TYPE" ] || TYPE="$DEFAULT_TYPE"

case "$TYPE" in
  *[!a-z0-9-]*|-*) _die "invalid integration.forge '$TYPE' (want lowercase letters, digits, '-')" ;;
esac
BACKEND="$BACKEND_DIR/$TYPE.sh"
if [ ! -r "$BACKEND" ]; then
  echo "forge: no backend for integration.forge '$TYPE' (looked for $BACKEND)." >&2
  echo "forge: implemented backends: $(cd "$BACKEND_DIR" 2>/dev/null && ls -1 *.sh 2>/dev/null \
        | sed 's/\.sh$//' | tr '\n' ' ')" >&2
  exit 1
fi

CONFIG='{}'
[ -n "$CTX" ] && CONFIG="$(jq -c --arg t "$TYPE" '.[$t] // {} | if type == "object" then . else {} end' <<<"$CTX")"

export BATON_FORGE_TYPE="$TYPE"
export BATON_FORGE_CONFIG="$CONFIG"
BATON_ROOT="$(dirname "$HERE")"
export BATON_ROOT

exec bash "$BACKEND" "$@"
