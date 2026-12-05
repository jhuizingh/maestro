#!/usr/bin/env bash
# baton — live sessions on this machine, whatever runs them.
#
#   sessions.sh list
#
# Prints a JSON array of {id, name, cwd, status, waiting_for, leaf, context}; status is working |
# idle | waiting | unknown. Dispatches to scripts/sessions/$BATON_SESSIONS_TYPE.sh (default
# claude-code; the agent backends set it, to `state` for baton's state directory).
# The contract is in references/sweep.md.
#
# `leaf` and `context` are the task a session works on: the backend's own when it knows (the
# state directory's session files do), else the task record (references/state.md) whose
# `worktree` holds the session's cwd, read through `hooks/run state read`. Null when neither says.
#
# Not for callers: list sessions with `agent.sh sessions`, which picks the context's agent. This is
# the layer each agent backend's `sessions` verb runs.
#
# Exit status: 0 the array (`[]` = none live), 1 cannot tell, 4 no such backend.
#
# Requires: jq.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
_die() { echo "sessions: $*" >&2; exit 1; }

case "${1:-}" in
  -h|--help) sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  list) [ $# -eq 1 ] || _die "list takes no arguments" ;;
  *) _die "unknown command '${1:-}'" ;;
esac
command -v jq >/dev/null 2>&1 || _die "jq is not installed"

TYPE="${BATON_SESSIONS_TYPE:-claude-code}"
[[ "$TYPE" =~ ^[a-z0-9-]+$ ]] || _die "bad backend name '$TYPE'"
BACKEND="$HERE/sessions/$TYPE.sh"
[ -x "$BACKEND" ] || { echo "sessions: no backend '$TYPE'" >&2; exit 4; }

OUT="$("$BACKEND" list)" || _die "backend '$TYPE' could not list sessions"
OUT="$(jq -ce 'if type == "array" and all(.[]; type == "object") then
    map({ id: (.id // null), name: (.name // null), cwd: (.cwd // ""),
          status: (.status as $s | if (["working","idle","waiting"] | index($s)) != null
                                   then $s else "unknown" end),
          waiting_for: (.waiting_for // null),
          leaf: (.leaf | strings // null), context: (if (.leaf | type) == "string" then .context // null else null end) })
  else error("not an array of objects") end' 2>/dev/null <<<"$OUT")" \
  || _die "backend '$TYPE' did not return a session array"

# A session the backend could not place: the task whose worktree holds its cwd (the deepest one).
# Nothing to place, or no state to read (no baton-hook binary): the list as it is.
if jq -e 'any(.[]; .leaf == null and .cwd != "")' >/dev/null <<<"$OUT"; then
  ST="$("$HERE/../hooks/run" state read </dev/null 2>/dev/null)" || ST=""
  jq -e 'type == "array"' >/dev/null 2>&1 <<<"$ST" || ST='[]'
  OUT="$(jq -c --argjson st "$ST" '
    [ $st[] | .context as $c | .tasks[]? | select((.worktree | type) == "string" and .worktree != "")
      | {leaf, context: $c, wt: (.worktree | sub("/+$"; ""))} ] as $wts
    | map(if .leaf != null or .cwd == "" then .
          else .cwd as $cwd
            | ([ $wts[] | select(.wt as $w | $cwd == $w or ($cwd | startswith($w + "/"))) ]
               | sort_by(.wt | length) | last) as $m
            | if $m == null then . else . + {leaf: $m.leaf, context: $m.context} end
          end)' <<<"$OUT")" || _die "could not place sessions on their tasks"
fi
printf '%s\n' "$OUT"
