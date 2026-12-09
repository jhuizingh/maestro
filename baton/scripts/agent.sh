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
# Handled here, for every backend: launch-argv/resume-argv's --dir (the launch step and the
# `env BATON_SESSION_DIR=` prefix, returned as `prefix` too) and --format, and checking the
# launch object's shape before anyone runs it; freshness's --format (json, or `export K='V'`
# lines) and checking the freshness object's shape.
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
    -h|--help) sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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
  freshness) ;;
  *) exec bash "$BACKEND" "$VERB" "$@" ;;
esac

# --- freshness: strip --format, check the backend's object, render it --------------------------
if [ "$VERB" = freshness ]; then
  FORMAT=json; PASS=()
  while [ $# -gt 0 ]; do
    case "$1" in
      --format) [ $# -ge 2 ] || _die "freshness: --format needs a value"; FORMAT="$2"; shift 2 ;;
      *) PASS+=("$1"); shift ;;
    esac
  done
  case "$FORMAT" in json|env) ;; *) _die "freshness: --format must be json or env, not '$FORMAT'" ;; esac
  OUT="$(bash "$BACKEND" freshness ${PASS[@]+"${PASS[@]}"})"; RC=$?
  [ "$RC" -eq 0 ] || exit "$RC"
  OBJ="$(jq -ce '
    if type == "object"
       and all(.running, .installed, .latest, .command; type == "string")
       and ([.state] | inside(["current","update-available","restart-needed","not-installed","unknown"]))
       and ([.action] | inside(["none","update","restart","install","investigate"]))
       and ([.running_drift] | inside(["none","behind","ahead","unknown"]))
       and (.warnings | type == "array" and all(.[]; type == "string"))
    then . else error("bad freshness object") end' 2>/dev/null <<<"$OUT")" \
    || _die "backend '$TYPE' returned a malformed freshness object"
  if [ "$FORMAT" = json ]; then printf '%s\n' "$OBJ"; exit 0; fi
  # One quoting rule, here: single quotes, with each ' written as '\''.
  jq -r '
    def q: "\u0027" + gsub("\u0027"; "\u0027\\\u0027\u0027") + "\u0027";
    [ ["RUNNING_VERSION", .running], ["INSTALLED_VERSION", .installed],
      ["LATEST_VERSION", .latest], ["PLUGIN_STATE", .state], ["PLUGIN_ACTION", .action],
      ["PLUGIN_COMMAND", .command], ["RUNNING_DRIFT", .running_drift],
      ["PLUGIN_WARNINGS", (.warnings | join("\n"))] ]
    | .[] | "export \(.[0])=\(.[1] | q)"' <<<"$OBJ"
  exit 0
fi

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

# The prefix: baton's launch step (hooks/run launch, which writes the provisional session record in
# the pane and execs the rest), then BATON_SESSION_DIR on the agent's process alone. `record` is the
# same step without a command or a seat, for the launching side to run before its launcher.
RUN="$(cd "$HERE/.." && pwd)/hooks/run"
OBJ="$(jq -ce --arg dir "$DIR" --arg run "$RUN" --arg type "$TYPE" '
  if type == "object"
     and (.argv | type == "array" and length > 0 and all(.[]; type == "string" and length > 0))
     and (.args | type == "array" and all(.[]; type == "string" and length > 0 and (test("\\s") | not)))
  then (if $dir == "" then []
        else [$run, "launch", "--agent", $type, "--dir", $dir, "--", "env", "BATON_SESSION_DIR=" + $dir]
        end) as $prefix
       | {argv: ($prefix + .argv), args: .args, prefix: $prefix}
       + (if $dir == "" then {}
          else {record: [$run, "launch", "--agent", $type, "--dir", $dir, "--record-only"]} end)
  else error("bad launch object") end' 2>/dev/null <<<"$OUT")" \
  || _die "backend '$TYPE' returned a malformed launch object for $VERB"

if [ "$FORMAT" = json ]; then
  printf '%s\n' "$OBJ"
else
  # Quote only what needs it, so the line a tmux pane shows stays readable.
  jq -r '.argv | map(if test("^[A-Za-z0-9_./=:@%+,-]+$") then . else @sh end) | join(" ")' <<<"$OBJ"
fi
