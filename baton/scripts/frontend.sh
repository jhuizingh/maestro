#!/usr/bin/env bash
# baton — the frontend command. The ONE baton surface a frontend (fermata, a statusline, a
# menu-bar app) calls. A frontend reads the state directory (references/state.md) and calls this
# for everything else; it never calls tracker.sh, forge.sh, agent.sh, resolve-context.sh or a
# backend's own tool.
#
#   frontend.sh [--context <name>] <verb> [args...]
#
# The contract (verbs, arguments, output, exit statuses, the interface version and how it may
# change) is references/frontend.md. This header covers only what the script itself does.
#
# --context takes a context NAME, as the state directory names it (contexts/<name>/). It is
# resolved here, so a frontend never runs resolve-context.sh or holds a context's JSON.
#
# EXIT STATUS: 0 ok; 1 usage or failure; 3 no such task or decision; 4 unsupported here (this
# baton or this tracker backend has no such verb); 5 no such context.
#
# Requires: jq (and what the seams behind each verb require).

set -uo pipefail

# The interface version. Bump it only for a change a frontend written against the old number
# would misread: a verb or argument removed or renamed, an output field removed or given a new
# meaning, an exit status reassigned. Adding a verb, an optional argument or an output field
# keeps the number (references/frontend.md, "Versioning").
FRONTEND_VERSION=1
VERBS='["version","refresh","reply","note","decide","resolve","resume-argv","session-names"]'

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"

_die()  { echo "frontend: $*" >&2; exit 1; }
_need() { [ "$2" -ge 2 ] || _die "$1 needs a value"; }

CONTEXT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --context) _need "$1" $#; CONTEXT="$2"; shift 2 ;;
    -h|--help) sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --) shift; break ;;
    -*) _die "unknown option '$1'" ;;
    *) break ;;
  esac
done

[ $# -ge 1 ] || _die "no verb given (try --help, or see references/frontend.md)"
command -v jq >/dev/null 2>&1 || _die "jq is not installed"
VERB="$1"; shift

_now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# --- the context, by name ----------------------------------------------------------------------
# Resolved from a neutral directory with BATON_CONTEXT set, so the frontend's own working
# directory never picks a different context than the one it named.
CTX=""
_resolve() {
  [ -n "$CONTEXT" ] || _die "$VERB needs --context <name>"
  case "$CONTEXT" in
    *[!a-z0-9-]*|-*) _die "invalid context name '$CONTEXT'" ;;
  esac
  local out
  out="$(cd "${TMPDIR:-/tmp}" && BATON_CONTEXT="$CONTEXT" "$HERE/resolve-context.sh" 2>/dev/null)" || out=""
  if ! jq -e --arg n "$CONTEXT" 'type == "object" and .name == $n' >/dev/null 2>&1 <<<"$out"; then
    echo "frontend: no such context '$CONTEXT'" >&2; exit 5
  fi
  CTX="$out"
}

# A tracker verb with the resolved context on stdin. Its exit status passes through: 3 and 4 mean
# here what they mean at the tracker seam.
_tracker() {
  local out rc
  out="$("$HERE/tracker.sh" --context - "$@" <<<"$CTX")"; rc=$?
  [ "$rc" -eq 0 ] || exit "$rc"
  printf '%s' "$out"
}

_ok() { jq -nc --arg verb "$VERB" --arg ctx "$CONTEXT" "$@"; }

case "$VERB" in

# --- version -----------------------------------------------------------------------------------
version)
  [ $# -eq 0 ] || _die "version takes no arguments"
  BV="$(jq -r '.version // ""' "$ROOT/.claude-plugin/plugin.json" 2>/dev/null)"
  jq -nc --argjson v "$FRONTEND_VERSION" --arg b "$BV" --argjson verbs "$VERBS" \
    '{frontend: $v, baton: $b, verbs: $verbs}'
  ;;

# --- refresh -----------------------------------------------------------------------------------
# Rate-limited, and in the background unless --wait: a key press must never block a frontend, and
# a frontend redrawing every second must not turn into a tracker read every second.
refresh)
  TASK=""; WAIT=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --task) _need "$1" $#; TASK="$2"; shift 2 ;;
      --wait) WAIT=1; shift ;;
      *) _die "refresh: unknown argument '$1'" ;;
    esac
  done
  _resolve
  STATE_SH="$HERE/state.sh"
  if [ ! -r "$STATE_SH" ]; then
    echo "frontend: refresh is not supported by this baton (no scripts/state.sh)" >&2; exit 4
  fi
  INTERVAL="${BATON_FRONTEND_REFRESH_INTERVAL:-30}"
  case "$INTERVAL" in ''|*[!0-9]*) INTERVAL=30 ;; esac

  # Throttle state lives beside the contexts, outside the state contract (state.md: other names
  # under baton/ are not part of it). One stamp per scope: the context, or one task in it.
  FDIR="${XDG_STATE_HOME:-$HOME/.local/state}/baton/frontend"
  mkdir -p "$FDIR" && chmod 700 "$FDIR" 2>/dev/null
  SCOPE="$CONTEXT"
  [ -n "$TASK" ] && SCOPE="$CONTEXT.task.$(printf '%s' "$TASK" | jq -sRr @uri)"
  STAMP="$FDIR/$SCOPE.refresh"
  NOW="$(date +%s)"
  LAST="$(cat "$STAMP" 2>/dev/null)"; case "$LAST" in ''|*[!0-9]*) LAST=0 ;; esac
  # A whole-context refresh covers every task in it, so it throttles a task refresh too.
  if [ -n "$TASK" ]; then
    CL="$(cat "$FDIR/$CONTEXT.refresh" 2>/dev/null)"; case "$CL" in ''|*[!0-9]*) CL=0 ;; esac
    [ "$CL" -gt "$LAST" ] && LAST="$CL"
  fi
  NEXT=$((LAST + INTERVAL))
  _when() { date -u -r "$1" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -d "@$1" +%Y-%m-%dT%H:%M:%SZ; }
  if [ "$NOW" -lt "$NEXT" ]; then
    _ok --arg task "$TASK" --arg next "$(_when "$NEXT")" \
      '{result: "throttled", context: $ctx, task: (if $task == "" then null else $task end), next_after: $next}'
    exit 0
  fi
  printf '%s\n' "$NOW" >"$STAMP.tmp.$$" && mv -f "$STAMP.tmp.$$" "$STAMP"

  ARGS=(refresh --context "$CONTEXT")
  [ -n "$TASK" ] && ARGS+=(--task "$TASK")
  RLOG="$FDIR/$SCOPE.refresh.log"
  if [ -n "$WAIT" ]; then
    (cd "${TMPDIR:-/tmp}" && BATON_CONTEXT="$CONTEXT" bash "$STATE_SH" "${ARGS[@]}") >"$RLOG" 2>&1; RC=$?
    if [ "$RC" -ne 0 ]; then
      echo "frontend: refresh failed (exit $RC); see $RLOG" >&2
      _ok --arg task "$TASK" --arg log "$RLOG" --argjson rc "$RC" \
        '{result: "failed", context: $ctx, task: (if $task == "" then null else $task end), exit: $rc, log: $log}'
      exit 1
    fi
    _ok --arg task "$TASK" --arg at "$(_now)" \
      '{result: "done", context: $ctx, task: (if $task == "" then null else $task end), at: $at}'
  else
    # Detached from the frontend: its own session, no terminal, output to the log.
    (cd "${TMPDIR:-/tmp}" && BATON_CONTEXT="$CONTEXT" nohup bash "$STATE_SH" "${ARGS[@]}" \
      >"$RLOG" 2>&1 </dev/null &) >/dev/null 2>&1
    _ok --arg task "$TASK" --arg at "$(_now)" --arg log "$RLOG" \
      '{result: "started", context: $ctx, task: (if $task == "" then null else $task end), at: $at, log: $log}'
  fi
  ;;

# --- reply -------------------------------------------------------------------------------------
# The user's input on one decision, typed in a frontend. `reopen` sends an answered one back to
# open. `response` is the orchestrator's kind and is not a frontend's to send.
reply)
  [ $# -ge 2 ] || _die "reply: usage: reply <task> <decision> --kind answer|question|reopen --text <t> [--by <who>] [--via <name>]"
  TASK="$1"; DID="$2"; shift 2
  KIND=""; TEXT=""; SEEN_TEXT=""; BY=user; VIA=frontend
  while [ $# -gt 0 ]; do
    case "$1" in
      --kind) _need "$1" $#; KIND="$2"; shift 2 ;;
      --text) _need "$1" $#; TEXT="$2"; SEEN_TEXT=1; shift 2 ;;
      --by)   _need "$1" $#; BY="$2"; shift 2 ;;
      --via)  _need "$1" $#; VIA="$2"; shift 2 ;;
      *) _die "reply: unknown argument '$1'" ;;
    esac
  done
  case "$KIND" in answer|question|reopen) ;; *) _die "reply: --kind must be answer, question or reopen" ;; esac
  [ -n "$SEEN_TEXT" ] || _die "reply: --text is required"
  _resolve
  _tracker reply "$TASK" "$DID" --kind "$KIND" --text "$TEXT" --by "$BY" --via "$VIA" >/dev/null
  _ok --arg task "$TASK" --arg did "$DID" --arg kind "$KIND" \
    '{result: "recorded", context: $ctx, task: $task, decision: $did, kind: $kind}'
  ;;

# --- note --------------------------------------------------------------------------------------
note)
  [ $# -ge 1 ] || _die "note: usage: note <task> --text <t>"
  TASK="$1"; shift
  TEXT=""; SEEN_TEXT=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --text) _need "$1" $#; TEXT="$2"; SEEN_TEXT=1; shift 2 ;;
      *) _die "note: unknown argument '$1'" ;;
    esac
  done
  [ -n "$TEXT" ] || _die "note: --text is required and may not be empty"
  _resolve
  _tracker note "$TASK" "$TEXT" >/dev/null
  _ok --arg task "$TASK" '{result: "recorded", context: $ctx, task: $task}'
  ;;

# --- decide ------------------------------------------------------------------------------------
# Pose a decision under an id the frontend minted, so a retry after a lost answer cannot pose it
# twice: an id that already exists on the task is "exists", not an error.
decide)
  [ $# -ge 1 ] || _die "decide: usage: decide <task> --id <did> --question <q> --option <o>... [--rec <n>] --by <who>"
  TASK="$1"; shift
  DID=""; Q=""; REC=""; BY=""; OPTS=()
  while [ $# -gt 0 ]; do
    case "$1" in
      --id)       _need "$1" $#; DID="$2"; shift 2 ;;
      --question) _need "$1" $#; Q="$2"; shift 2 ;;
      --option)   _need "$1" $#; OPTS+=(--option "$2"); shift 2 ;;
      --rec)      _need "$1" $#; REC="$2"; shift 2 ;;
      --by)       _need "$1" $#; BY="$2"; shift 2 ;;
      *) _die "decide: unknown argument '$1'" ;;
    esac
  done
  [ -n "$DID" ] || _die "decide: --id is required (the frontend mints it, so a retry is safe)"
  [ -n "$Q" ]   || _die "decide: --question is required"
  [ -n "$BY" ]  || _die "decide: --by is required"
  _resolve
  ALL="$(_tracker decisions "$TASK" --all)" || exit $?
  if jq -e --arg d "$DID" 'type == "array" and any(.[]; .id == $d)' >/dev/null 2>&1 <<<"$ALL"; then
    _ok --arg task "$TASK" --arg did "$DID" '{result: "exists", context: $ctx, task: $task, decision: $did}'
    exit 0
  fi
  ARGS=(decide "$TASK" --question "$Q" ${OPTS[@]+"${OPTS[@]}"} --by "$BY" --id "$DID")
  [ -n "$REC" ] && ARGS+=(--rec "$REC")
  _tracker "${ARGS[@]}" >/dev/null
  _ok --arg task "$TASK" --arg did "$DID" '{result: "posed", context: $ctx, task: $task, decision: $did}'
  ;;

# --- resolve -----------------------------------------------------------------------------------
resolve)
  [ $# -ge 2 ] || _die "resolve: usage: resolve <task> <decision> --outcome <text> --by <who>"
  TASK="$1"; DID="$2"; shift 2
  OUTCOME=""; BY=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --outcome) _need "$1" $#; OUTCOME="$2"; shift 2 ;;
      --by)      _need "$1" $#; BY="$2"; shift 2 ;;
      *) _die "resolve: unknown argument '$1'" ;;
    esac
  done
  [ -n "$OUTCOME" ] || _die "resolve: --outcome is required"
  [ -n "$BY" ]      || _die "resolve: --by is required"
  _resolve
  _tracker resolve "$TASK" "$DID" --outcome "$OUTCOME" --by "$BY" >/dev/null
  _ok --arg task "$TASK" --arg did "$DID" '{result: "resolved", context: $ctx, task: $task, decision: $did}'
  ;;

# --- resume-argv -------------------------------------------------------------------------------
# The command line that reopens an agent session: the agent seam's, with the named context's
# agent settings when a context is given. A session outside every context resumes without one.
resume-argv)
  AGENT=""; SID=""; DIR=""; FORMAT=sh
  while [ $# -gt 0 ]; do
    case "$1" in
      --agent)  _need "$1" $#; AGENT="$2"; shift 2 ;;
      --dir)    _need "$1" $#; DIR="$2"; shift 2 ;;
      --format) _need "$1" $#; FORMAT="$2"; shift 2 ;;
      -*) _die "resume-argv: unknown argument '$1'" ;;
      *) [ -z "$SID" ] || _die "resume-argv: one session id only"; SID="$1"; shift ;;
    esac
  done
  [ -n "$SID" ]   || _die "resume-argv: usage: resume-argv <session-id> --agent <type> --dir <abs path> [--format sh|json]"
  [ -n "$AGENT" ] || _die "resume-argv: --agent is required (the session file's \"agent\")"
  [ -n "$DIR" ]   || _die "resume-argv: --dir is required"
  ACTX=()
  if [ -n "$CONTEXT" ]; then _resolve; ACTX=(--context -); fi
  exec "$HERE/agent.sh" ${ACTX[@]+"${ACTX[@]}"} --type "$AGENT" resume-argv "$SID" \
    --dir "$DIR" --format "$FORMAT" <<<"$CTX"
  ;;

# --- session-names -----------------------------------------------------------------------------
# The tmux session names baton gives the task in a worktree: current first, then legacy. Empty
# when the directory is not a baton worktree.
session-names)
  WT=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --worktree) _need "$1" $#; WT="$2"; shift 2 ;;
      *) _die "session-names: unknown argument '$1'" ;;
    esac
  done
  [ -n "$WT" ] || _die "session-names: --worktree is required"
  OUT="$(cd "${TMPDIR:-/tmp}" && "$HERE/task-identity.sh" --worktree "$WT" --format json 2>/dev/null)" || OUT='{}'
  jq -c '{names: [.session_name, .session_name_legacy | strings | select(. != "")]}' <<<"$OUT" 2>/dev/null \
    || echo '{"names":[]}'
  ;;

*)
  echo "frontend: unknown verb '$VERB' (this baton has: $(jq -r 'join(", ")' <<<"$VERBS"))" >&2
  exit 4
  ;;
esac
