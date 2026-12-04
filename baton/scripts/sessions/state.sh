#!/usr/bin/env bash
# baton — sessions backend: baton's own state directory (references/state.md), for any agent.
#
# Reads the session files baton's hooks write, through `hooks/run state sessions`: every context
# on this machine, a session listed while it is neither `ended` nor dead (its pid gone).
# `needs_input` and `needs_permission` are both `waiting`.
#
# Without the baton-hook binary the hooks write nothing, so there is nothing true to say: this
# fails ("cannot tell") rather than printing an empty list. baton:doctor offers the install.
#
# Requires: jq, the baton-hook binary.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
_die() { echo "sessions(state): $*" >&2; exit 1; }

[ "${1:-}" = list ] || _die "unknown command '${1:-}'"
RUN="$HERE/../../hooks/run"
[ -x "$RUN" ] || _die "no hooks/run beside the scripts"

OUT="$("$RUN" state sessions </dev/null)" || _die "baton-hook state sessions failed"
[ -n "$OUT" ] || _die "the baton-hook binary is not installed (run baton:doctor), so no session state is written"
jq -ce 'if type == "array" then . else error("not an array") end' 2>/dev/null <<<"$OUT" \
  || _die "baton-hook state sessions printed something other than a session array"
