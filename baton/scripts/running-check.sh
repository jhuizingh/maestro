#!/usr/bin/env bash
# baton — warn when the baton a skill is running is not the installed one (jbh-oyt).
#
#   running-check.sh --skill-dir <dir> [--context <file|->] [--format text|json]
#
# A session loads its skills once, at start. `align` updates the plugin and says "restart needed"
# once, and nothing says it again: a long session keeps following the old skills' procedures for
# hours. That is harmless for most skills and lasting damage for the ones that write on-disk
# identity (baton:start mints the identity carrier, baton:resume backfills it). Those skills call
# this before acting.
#
# WHY --skill-dir, and not this script's own location. A skill's Bash shell does not reliably get
# $CLAUDE_PLUGIN_ROOT, so the entry hop (references/locating-baton.md) finds scripts through the
# install record — which IS the installed copy. Asked from there, RUNNING always equals
# INSTALLED and the check could never fire. The only honest reading of RUNNING is where the
# skill's own text was loaded from, which Claude Code substitutes into a skill as
# ${CLAUDE_SKILL_DIR} (<root>/skills/<name>). An agent that does not substitute it leaves the
# shell variable, normally unset, so --skill-dir arrives empty and this says nothing.
#
# REPORTS, NEVER GATES. It reuses `agent.sh freshness` (the three-version report, whose
# `running_drift` field is the RUNNING-vs-INSTALLED comparison) with --no-fetch, so it reads only
# local files: cheap enough for every start. Exit 0 whatever it finds, including when it cannot
# tell; non-zero only for a usage error. Callers carry on regardless of the output.
#
# Output, --format text (default): nothing when the versions agree or either is unknown; else
# one warning paragraph, prefixed "baton: ". --format json: {"drift", "running", "installed",
# "command", "message"} with message "" when there is nothing to say.

set -uo pipefail

HERE="$(cd -P "$(dirname "$0")" && pwd)"
SKILL_DIR=""; CTX_SRC=""; FORMAT=text

_die() { echo "running-check: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --skill-dir) [ $# -ge 2 ] || _die "--skill-dir needs a value"; SKILL_DIR="$2"; shift 2 ;;
    --context)   [ $# -ge 2 ] || _die "--context needs a value"; CTX_SRC="$2"; shift 2 ;;
    --format)    [ $# -ge 2 ] || _die "--format needs a value"; FORMAT="$2"; shift 2 ;;
    -h|--help)   sed -n '2,/^$/p' "$0"; exit 0 ;;
    *) _die "unknown argument '$1'" ;;
  esac
done
case "$FORMAT" in text|json) ;; *) _die "--format must be text or json, not '$FORMAT'" ;; esac

_emit() {   # <drift> <running> <installed> <command> <message>
  if [ "$FORMAT" = json ]; then
    jq -cn --arg d "$1" --arg r "$2" --arg i "$3" --arg c "$4" --arg m "$5" \
      '{drift: $d, running: $r, installed: $i, command: $c, message: $m}'
  elif [ -n "$5" ]; then
    printf 'baton: %s\n' "$5"
  fi
  exit 0
}

# <root>/skills/<name> -> <root>. Anything that is not a directory (empty, or an unsubstituted
# placeholder) means the running copy is unknown: say nothing.
ROOT=""
[ -n "$SKILL_DIR" ] && [ -d "$SKILL_DIR" ] && ROOT="$(cd -P "$SKILL_DIR/../.." 2>/dev/null && pwd)"
[ -n "$ROOT" ] || _emit unknown "" "" "" ""

ARGS=(); [ -n "$CTX_SRC" ] && ARGS=(--context "$CTX_SRC")
F="$("$HERE/agent.sh" ${ARGS[@]+"${ARGS[@]}"} freshness --no-fetch --running "$ROOT" 2>/dev/null)" || F=""
DRIFT="$(jq -r '.running_drift // "unknown"' <<<"$F" 2>/dev/null)"; [ -n "$DRIFT" ] || DRIFT=unknown
RUN="$(jq -r '.running // ""' <<<"$F" 2>/dev/null)"
INST="$(jq -r '.installed // ""' <<<"$F" 2>/dev/null)"
CMD="$(jq -r '.command // ""' <<<"$F" 2>/dev/null)"

case "$DRIFT" in
  behind)
    _emit "$DRIFT" "$RUN" "$INST" "$CMD" \
      "this session is running baton $RUN, but $INST is installed. Restart the session to pick it up; until then this skill follows $RUN's steps." ;;
  ahead)
    _emit "$DRIFT" "$RUN" "$INST" "$CMD" \
      "this session is running baton $RUN, but the install record says $INST, so scripts found through the record are older than this skill and may lack what it calls.${CMD:+ Update with: $CMD}" ;;
  *)
    _emit "$DRIFT" "$RUN" "$INST" "$CMD" "" ;;
esac
