#!/usr/bin/env bash
# baton — sessions backend: kiro-cli, read from its own session files (docs/kiro-agent-plan.md,
# Appendix A).
#
# A live session is a lease, $KIRO_HOME/session-leases/<id>.lease ({pid, …}), whose process is
# still running: kiro leaves the lease behind when the process exits. Its title and directory
# come from $KIRO_HOME/sessions/<cwd-hash>/<id>/session.json.
#
# Status is always `unknown`. kiro's own `status` field reads `idle` while a session is busy, so
# it is not used. agent/kiro.sh merges these leases with the state directory's sessions
# (sessions/state.sh); live status for kiro comes from there once kiro's hooks write it (plan 4f).
#
# Requires: jq.

set -uo pipefail

_die() { echo "sessions(kiro): $*" >&2; exit 1; }

[ "${1:-}" = list ] || _die "unknown command '${1:-}'"

KH="${KIRO_HOME:-$HOME/.kiro}"
LEASES="$KH/session-leases"
[ -d "$LEASES" ] || { echo '[]'; exit 0; }

for lease in "$LEASES"/*.lease; do
  [ -f "$lease" ] || continue
  id="$(basename "$lease" .lease)"
  pid="$(jq -r '.pid // empty | numbers' "$lease" 2>/dev/null)"
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null || continue
  meta=""
  for m in "$KH"/sessions/*/"$id"/session.json; do [ -f "$m" ] && { meta="$m"; break; }; done
  if [ -n "$meta" ]; then
    jq -c --arg id "$id" '{id: $id, name: (.title // null),
      cwd: ((.workspacePaths // [])[0] // ""), status: "unknown", waiting_for: null}' "$meta" 2>/dev/null \
      || jq -cn --arg id "$id" '{id: $id, name: null, cwd: "", status: "unknown", waiting_for: null}'
  else
    jq -cn --arg id "$id" '{id: $id, name: null, cwd: "", status: "unknown", waiting_for: null}'
  fi
done | jq -cs .
