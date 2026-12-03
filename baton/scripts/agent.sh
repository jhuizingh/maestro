#!/usr/bin/env bash
# baton — the agent seam. ONE dispatch point; the coding agent is chosen here and nowhere else.
#
#   agent.sh [--context <file|->] [--type <name>] <verb> [args...]
#
# The contract (verbs, the launch and capabilities objects, BATON_SESSION_DIR, what a backend
# implements) is references/agent.md. This header covers only what dispatching does.
#
# BACKEND SELECTION, in order:
#   1. --type <name>      explicit
#   2. .agent.type        from the resolved context
#   3. claude-code        the default, so a context with no `agent` block is unchanged
#
# The backend is scripts/agent/<type>.sh, run as its own process with BATON_AGENT_TYPE,
# BATON_AGENT_CONFIG (the context's `agent` block as JSON) and BATON_ROOT exported.
#
# Handled here, for every backend: launch-argv/resume-argv's --dir (the `env BATON_SESSION_DIR=`
# prefix) and --format, and checking the launch object's shape before anyone runs it.
#
# EXIT STATUS: 0 ok; 1 usage, unreadable context, missing backend, or a backend that broke the
# output contract; 4 this backend does not support the verb.
#
# Requires: jq.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BACKEND_DIR="$HERE/agent"
DEFAULT_TYPE=claude-code

CTX_SRC=""
TYPE=""

_die() { echo "agent: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --context) [ $# -ge 2 ] || _die "option '$1' needs a value"; CTX_SRC="$2"; shift 2 ;;
    --type)    [ $# -ge 2 ] || _die "option '$1' needs a value"; TYPE="$2";    shift 2 ;;
    -h|--help) sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --) shift; break ;;
    -*) _die "unknown option '$1'" ;;
    *) break ;;
  esac
done

[ $# -ge 1 ] || _die "no verb given (try --help, or see references/agent.md)"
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
elif [ -z "$TYPE" ]; then
  # No context resolves outside a registered workspace; that is the default agent, not an error.
  if [ -x "$HERE/resolve-context.sh" ]; then
    CTX="$("$HERE/resolve-context.sh" 2>/dev/null)" || CTX=""
    jq -e 'type == "object"' >/dev/null 2>&1 <<<"$CTX" || CTX=""
  fi
fi

CONFIG='{}'
if [ -n "$CTX" ]; then
  CONFIG="$(jq -c '.agent // {} | if type == "object" then . else {} end' <<<"$CTX")"
  [ -n "$TYPE" ] || TYPE="$(jq -r '.type // empty | strings' <<<"$CONFIG")"
fi
[ -n "$TYPE" ] || TYPE="$DEFAULT_TYPE"

case "$TYPE" in
  *[!a-z0-9-]*|-*) _die "invalid agent.type '$TYPE' (want lowercase letters, digits, '-')" ;;
esac
BACKEND="$BACKEND_DIR/$TYPE.sh"
if [ ! -r "$BACKEND" ]; then
  echo "agent: no backend for agent.type '$TYPE' (looked for $BACKEND)." >&2
  echo "agent: implemented backends: $(cd "$BACKEND_DIR" 2>/dev/null && ls -1 *.sh 2>/dev/null \
        | sed 's/\.sh$//' | tr '\n' ' ')" >&2
  exit 1
fi

export BATON_AGENT_TYPE="$TYPE"
export BATON_AGENT_CONFIG="$CONFIG"
BATON_ROOT="$(dirname "$HERE")"
export BATON_ROOT

VERB="$1"; shift

case "$VERB" in
  launch-argv|resume-argv) ;;
  *) exec bash "$BACKEND" "$VERB" "$@" ;;
esac

# --- launch-argv / resume-argv: strip our options, check the backend, add the env prefix -------
DIR=""; FORMAT=json; SEEN_DIR=""
PASS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --dir)    [ $# -ge 2 ] || _die "$VERB: --dir needs a value"; DIR="$2"; SEEN_DIR=1; shift 2 ;;
    --format) [ $# -ge 2 ] || _die "$VERB: --format needs a value"; FORMAT="$2"; shift 2 ;;
    *) PASS+=("$1"); shift ;;
  esac
done
case "$FORMAT" in json|sh) ;; *) _die "$VERB: --format must be json or sh, not '$FORMAT'" ;; esac
if [ -n "$SEEN_DIR" ]; then
  [ -n "$DIR" ] || _die "$VERB: --dir is empty"
  case "$DIR" in /*) ;; *) _die "$VERB: --dir must be an absolute path, not '$DIR'" ;; esac
fi

OUT="$(bash "$BACKEND" "$VERB" ${PASS[@]+"${PASS[@]}"})"; RC=$?
[ "$RC" -eq 0 ] || exit "$RC"

OBJ="$(jq -ce --arg dir "$DIR" '
  if type == "object"
     and (.argv | type == "array" and length > 0 and all(.[]; type == "string" and length > 0))
     and (.args | type == "array" and all(.[]; type == "string" and length > 0 and (test("\\s") | not)))
  then {argv: ((if $dir == "" then [] else ["env", "BATON_SESSION_DIR=" + $dir] end) + .argv),
        args: .args}
  else error("bad launch object") end' 2>/dev/null <<<"$OUT")" \
  || _die "backend '$TYPE' returned a malformed launch object for $VERB"

if [ "$FORMAT" = json ]; then
  printf '%s\n' "$OBJ"
else
  # Quote only what needs it, so the line a tmux pane shows stays readable.
  jq -r '.argv | map(if test("^[A-Za-z0-9_./=:@%+,-]+$") then . else @sh end) | join(" ")' <<<"$OBJ"
fi
