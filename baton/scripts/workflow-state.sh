#!/usr/bin/env bash
# baton — derive one task's workflow state: phase, ball and flags (references/workflow-state.md).
#
# A pure function, like cleanup-verdict.sh: the caller gathers every input and passes them as one
# JSON object on stdin; nothing is looked up here. The derivation itself is baton-state's
# (`baton-hook state derive`), run through hooks/run, which finds the binary.
#
# Usage:
#   workflow-state.sh [--now <RFC 3339>] [--format json|env] < inputs.json
#
# The inputs object and the output are defined in references/workflow-state.md. With
# --format env:
#   WORKFLOW_PHASE WORKFLOW_BALL WORKFLOW_GROUP WORKFLOW_HEADLINE
#   WORKFLOW_WHO     comma-separated          WORKFLOW_UNTIL   a date, or empty
#   WORKFLOW_FLAGS   space-separated
#   STATE STATE_LABEL                         the compatibility token and its phrase
#   STATE_REASON STATE_NEXT                   one line each
#   STATE_NOTES                               newline-separated
#
# Exit status: 0 with a derived state (including ball `unknown`); 1 for a usage error, unreadable
# inputs, or no baton-hook binary that knows `state derive` (baton:doctor installs it).
#
# Requires: bash, jq, the baton-hook binary.

set -uo pipefail

BATON="$(cd -P "$(dirname "$0")/.." && pwd)"
FORMAT=json; NOW=""
_die() { echo "workflow-state: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --now)    NOW="${2:-}";    shift 2 || _die "option '$1' needs a value" ;;
    --format) FORMAT="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
    *) _die "unknown argument '$1'" ;;
  esac
done
case "$FORMAT" in json|env) ;; *) _die "unknown --format '$FORMAT' (want json or env)" ;; esac

INPUTS="$(cat)"
OUT="$("$BATON/hooks/run" state derive ${NOW:+--now} ${NOW:+"$NOW"} <<<"$INPUTS")" || {
  [ -n "$OUT" ] && printf '%s\n' "$OUT" >&2
  _die "the derivation failed (see above)"
}
[ -n "$OUT" ] || _die "no baton-hook binary that knows 'state derive' (baton:doctor installs it)"
jq -e 'has("phase")' >/dev/null 2>&1 <<<"$OUT" \
  || _die "baton-hook returned no workflow state; is it older than the plugin? (baton:doctor)"

case "$FORMAT" in
  json) jq . <<<"$OUT" ;;
  env)
    jq -r '
      def q: tostring | @sh;
      "export WORKFLOW_PHASE=\(.phase | q)",
      "export WORKFLOW_BALL=\(.ball | q)",
      "export WORKFLOW_GROUP=\(.group | q)",
      "export WORKFLOW_HEADLINE=\(.headline | q)",
      "export WORKFLOW_WHO=\(.who | join(", ") | q)",
      "export WORKFLOW_UNTIL=\(.until // "" | q)",
      "export WORKFLOW_FLAGS=\(.flags | join(" ") | q)",
      "export STATE=\(.compat.state | q)",
      "export STATE_LABEL=\(.compat.label | q)",
      "export STATE_REASON=\(.reason | q)",
      "export STATE_NEXT=\(.next | q)",
      "export STATE_NOTES=\(.notes | join("\n") | q)"
    ' <<<"$OUT"
    ;;
esac
