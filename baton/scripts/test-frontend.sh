#!/usr/bin/env bash
# baton — tests for the frontend command, scripts/frontend.sh (references/frontend.md).
#
# What is pinned, and why:
#
#   VERSION.          `version` names the interface number and every verb, and the verb list
#                     matches the verbs the script actually dispatches and the reference documents.
#                     A frontend checks it at startup; a list that lies sends it down a path that
#                     exits 4.
#   CONTEXT BY NAME.  --context is a name, resolved here from a neutral directory with
#                     BATON_CONTEXT set; an unknown name is exit 5, never a silent fallback to the
#                     context of the caller's working directory.
#   PASSTHROUGH.      Each write reaches the tracker seam as the documented verb, with the
#                     resolved context on stdin, and its 3 (not found) and 4 (unsupported) come
#                     back unchanged. `reply` refuses `--kind response` (the orchestrator's).
#   DECIDE IS SAFE TO RETRY.  An id already on the task is "exists", and nothing is posed twice.
#   REFRESH.          Throttled per scope (a context refresh throttles its tasks too), detached
#                     unless --wait, and exit 4 when this baton has no state.sh.
#   RESUME-ARGV.      The agent seam's line, with the context only when one was named.
#
# Hermetic: frontend.sh runs from a temp scripts/ directory whose seams (tracker.sh, agent.sh,
# resolve-context.sh, task-identity.sh, state.sh) are stubs that log their arguments.
# Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
SRC="$HERE/frontend.sh"
REF="$ROOT/references/frontend.md"
for f in "$SRC" "$REF"; do [ -r "$f" ] || { echo "not found: $f" >&2; exit 2; }; done
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }
_hasnt() { case "$2" in *"$3"*) _bad "$1" "'$2' contains '$3'" ;; *) _ok "$1" ;; esac; }

unset BATON_CONTEXT CLAUDE_PLUGIN_ROOT BATON_FRONTEND_REFRESH_INTERVAL
export HOME="$TMP/home" XDG_STATE_HOME="$TMP/state"; mkdir -p "$HOME"
export LOG="$TMP/calls.log"; : >"$LOG"

# --- a baton tree whose seams are stubs --------------------------------------------------------
B="$TMP/baton"; S="$B/scripts"; mkdir -p "$S" "$B/.claude-plugin"
echo '{"name":"baton","version":"9.9.9"}' >"$B/.claude-plugin/plugin.json"
cp "$SRC" "$S/frontend.sh"
F="$S/frontend.sh"

# resolve-context: knows `alpha` and `beta`, only through BATON_CONTEXT, and records the cwd.
cat >"$S/resolve-context.sh" <<'EOF'
#!/usr/bin/env bash
printf 'resolve %s cwd=%s\n' "${BATON_CONTEXT:-}" "$PWD" >>"$LOG"
case "${BATON_CONTEXT:-}" in
  alpha|beta) printf '{"name":"%s","task_tracking":{"type":"beads"}}\n' "$BATON_CONTEXT" ;;
  *) echo "no context" >&2; exit 1 ;;
esac
EOF
# tracker: logs argv and the context it got on stdin; task `gone` is 3, verb `note` on beta is 4.
cat >"$S/tracker.sh" <<'EOF'
#!/usr/bin/env bash
CTXIN="$(cat)"
printf 'tracker ctx=%s %s\n' "$(jq -r .name <<<"$CTXIN" 2>/dev/null)" "$*" >>"$LOG"
[ "$1 $2" = "--context -" ] || { echo "no --context -" >&2; exit 1; }
shift 2
[ "${2:-}" = gone ] && { echo "no such task" >&2; exit 3; }
[ "$1" = note ] && [ "$(jq -r .name <<<"$CTXIN")" = beta ] && exit 4
case "$1" in
  decisions) echo '[{"id":"dold","status":"open"}]' ;;
  reply|note|decide|resolve) echo '{}' ;;
esac
EOF
cat >"$S/agent.sh" <<'EOF'
#!/usr/bin/env bash
CTXIN="$(cat)"
N="$(jq -r '.name // empty' <<<"$CTXIN" 2>/dev/null)"
printf 'agent ctx=%s %s\n' "${N:-none}" "$*" >>"$LOG"
echo "resume-line"
EOF
cat >"$S/task-identity.sh" <<'EOF'
#!/usr/bin/env bash
case "$2" in
  /wt) echo '{"leaf":"x-1","session_name":"one-x-1","session_name_legacy":"x-1-one"}' ;;
  /nolegacy) echo '{"leaf":"x-2","session_name":"two-x-2","session_name_legacy":""}' ;;
  *) exit 1 ;;
esac
EOF
cat >"$S/state.sh" <<'EOF'
#!/usr/bin/env bash
printf 'state %s ctxenv=%s\n' "$*" "${BATON_CONTEXT:-}" >>"$LOG"
[ -n "${STATE_FAIL:-}" ] && { echo boom >&2; exit 2; }
[ -n "${STATE_SLEEP:-}" ] && sleep "$STATE_SLEEP"
echo refreshed
EOF
chmod +x "$S"/*.sh

_log() { cat "$LOG"; }
_reset() { : >"$LOG"; }

echo "version"
OUT="$("$F" version)"
_eq "interface number" "$(jq -r .frontend <<<"$OUT")" "1"
_eq "baton version from plugin.json" "$(jq -r .baton <<<"$OUT")" "9.9.9"
LISTED="$(jq -r '.verbs | sort | join(" ")' <<<"$OUT")"
DISPATCHED="$(sed -n 's/^\([a-z-]*\))$/\1/p' "$SRC" | sort | tr '\n' ' ' | sed 's/ $//')"
_eq "listed verbs are the dispatched verbs" "$LISTED" "$DISPATCHED"
DOCUMENTED="$(sed -n 's/^### `\([a-z-]*\)`.*/\1/p' "$REF" | sort | tr '\n' ' ' | sed 's/ $//')"
_eq "listed verbs are the documented verbs" "$LISTED" "$DOCUMENTED"
"$F" bogus 2>/dev/null; _eq "unknown verb is 4 (a newer frontend on an older baton)" "$?" "4"

echo "context by name"
_reset
( cd "$TMP" && "$F" --context nope note t-1 --text x 2>/dev/null ); _eq "unknown context is 5" "$?" "5"
"$F" --context 'Bad/Name' note t-1 --text x 2>/dev/null; _eq "malformed name is 1" "$?" "1"
"$F" note t-1 --text x 2>/dev/null; _eq "a write without --context is 1" "$?" "1"
_reset
( cd "$HOME" && "$F" --context alpha note t-1 --text hello >/dev/null )
_hasnt "resolved away from the caller's directory" "$(_log | grep '^resolve')" "cwd=$HOME"

echo "writes pass through the tracker seam"
_reset
OUT="$("$F" --context alpha reply t-1 d1 --kind answer --text 'use commas')"
_eq "reply result" "$(jq -r '.result + " " + .kind' <<<"$OUT")" "recorded answer"
_has "reply argv" "$(_log)" "tracker ctx=alpha --context - reply t-1 d1 --kind answer --text use commas --by user --via frontend"
_reset
"$F" --context alpha reply t-1 d1 --kind question --text '?' --via fermata --by me >/dev/null
_has "reply --via/--by" "$(_log)" "--by me --via fermata"
"$F" --context alpha reply t-1 d1 --kind response --text x 2>/dev/null; _eq "reply --kind response refused" "$?" "1"
_reset
OUT="$("$F" --context alpha reply t-1 d1 --kind reopen --text 'not an answer' --via fermata)"
_eq "reply --kind reopen result" "$(jq -r '.result + " " + .kind' <<<"$OUT")" "recorded reopen"
_has "reply --kind reopen argv" "$(_log)" "reply t-1 d1 --kind reopen --text not an answer --by user --via fermata"
"$F" --context alpha reply t-1 d1 --kind answer 2>/dev/null; _eq "reply without --text refused" "$?" "1"
_reset
"$F" --context alpha reply t-1 d1 --kind answer --text '' >/dev/null; _eq "an empty answer is allowed" "$?" "0"
"$F" --context alpha reply gone d1 --kind answer --text x 2>/dev/null; _eq "not found passes through as 3" "$?" "3"
_reset
"$F" --context alpha note t-1 --text 'a note' >/dev/null
_has "note argv" "$(_log)" "tracker ctx=alpha --context - note t-1 a note"
"$F" --context beta note t-1 --text x 2>/dev/null; _eq "unsupported passes through as 4" "$?" "4"
"$F" --context alpha note t-1 --text '' 2>/dev/null; _eq "empty note refused" "$?" "1"
_reset
OUT="$("$F" --context alpha resolve t-1 d1 --outcome 'answered in the session' --by fermata)"
_eq "resolve result" "$(jq -r .result <<<"$OUT")" "resolved"
_has "resolve argv" "$(_log)" "resolve t-1 d1 --outcome answered in the session --by fermata"
"$F" --context alpha resolve t-1 d1 --by fermata 2>/dev/null; _eq "resolve without --outcome refused" "$?" "1"

echo "decide is safe to retry"
_reset
OUT="$("$F" --context alpha decide t-1 --id dnew --question 'Which?' --option a --option 'b c' --rec 2 --by fermata)"
_eq "new id is posed" "$(jq -r .result <<<"$OUT")" "posed"
_has "decide argv" "$(_log)" "decide t-1 --question Which? --option a --option b c --by fermata --id dnew --rec 2"
_reset
OUT="$("$F" --context alpha decide t-1 --id dold --question 'Which?' --by fermata)"
_eq "existing id is exists" "$(jq -r .result <<<"$OUT")" "exists"
_hasnt "nothing posed twice" "$(_log)" " decide "
"$F" --context alpha decide t-1 --question q --by x 2>/dev/null; _eq "decide without --id refused" "$?" "1"
"$F" --context alpha decide gone --id d9 --question q --by x 2>/dev/null; _eq "decide on a missing task is 3" "$?" "3"

echo "resume-argv"
_reset
_eq "line from the agent seam" "$("$F" resume-argv sess-1 --agent kiro --dir /w)" "resume-line"
_has "no context: none passed" "$(_log)" "agent ctx=none --type kiro resume-argv sess-1 --dir /w --format sh"
_reset
"$F" --context alpha resume-argv sess-1 --agent claude-code --dir /w --format json >/dev/null
_has "named context passed on stdin" "$(_log)" "agent ctx=alpha --context - --type claude-code resume-argv sess-1 --dir /w --format json"
"$F" resume-argv sess-1 --dir /w 2>/dev/null; _eq "no --agent refused" "$?" "1"

echo "session-names"
_eq "current then legacy" "$("$F" session-names --worktree /wt)" '{"names":["one-x-1","x-1-one"]}'
_eq "blank legacy dropped" "$("$F" session-names --worktree /nolegacy)" '{"names":["two-x-2"]}'
_eq "not a baton worktree" "$("$F" session-names --worktree /elsewhere)" '{"names":[]}'

echo "refresh"
_reset
OUT="$("$F" --context alpha refresh --wait)"
_eq "--wait runs it" "$(jq -r .result <<<"$OUT")" "done"
_has "delegates to state.sh refresh" "$(_log)" "state refresh --context alpha ctxenv=alpha"
OUT="$("$F" --context alpha refresh --wait)"
_eq "a second within the interval is throttled" "$(jq -r .result <<<"$OUT")" "throttled"
_has "and says when" "$(jq -r .next_after <<<"$OUT")" "T"
OUT="$("$F" --context alpha refresh --task t-1)"
_eq "a context refresh throttles its tasks" "$(jq -r .result <<<"$OUT")" "throttled"
_reset
OUT="$(BATON_FRONTEND_REFRESH_INTERVAL=0 STATE_SLEEP=2 "$F" --context beta refresh --task 'wk/1')"
_eq "background refresh returns at once" "$(jq -r .result <<<"$OUT")" "started"
_has "task id encoded in the log name" "$(jq -r .log <<<"$OUT")" "beta.task.wk%2F1.refresh.log"
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
  grep -q '^state ' "$LOG" && break; sleep 0.2
done
_has "background run reached state.sh" "$(_log)" "state refresh --context beta --task wk/1"
OUT="$(BATON_FRONTEND_REFRESH_INTERVAL=0 STATE_FAIL=1 "$F" --context beta refresh --wait 2>/dev/null)"; RC=$?
_eq "a failed --wait refresh is 1" "$RC" "1"
_eq "and says so" "$(jq -r .result <<<"$OUT")" "failed"
rm "$S/state.sh"
BATON_FRONTEND_REFRESH_INTERVAL=0 "$F" --context alpha refresh 2>/dev/null; _eq "no state.sh is 4" "$?" "4"
_eq "state dir private" "$(stat -c %a "$XDG_STATE_HOME/baton/frontend" 2>/dev/null || stat -f %Lp "$XDG_STATE_HOME/baton/frontend")" "700"

echo
echo "frontend.sh: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
