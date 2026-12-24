#!/usr/bin/env bash
# baton — keep the state directory (references/state.md) in step with the tracker and the forge.
#
#   state.sh [--context <file|->] refresh [--context <name>] [--task <id>] [--if-older <seconds>]
#                                         [--background] [--no-forge]
#
# refresh rebuilds a context's state files from what the tracker and the forge show now: every
# active task's `tracker`, `decisions` and `branches` parts, the change request on each branch
# (with its checks, their runs and reviews), a pr-review task's `review` verdict (pr-review.sh
# rank), and `context.json` (who you are, the active list, the counts).
# Task files that stopped being active and have no local work here are deleted. This is how
# writes made on other machines, and by other tools, reach this machine's files.
#
#   --context <name>   (after the verb) the context by name, as BATON_CONTEXT names it; before the
#                      verb, --context takes resolved context JSON, as tracker.sh's does. With
#                      neither, the context resolves from the working directory
#   --task <id>        only that task's file (created if the tracker shows it active); the
#                      summary is left alone
#   --if-older <s>     do nothing when the last refresh (context.json's `tasks.observed_at`, or
#                      with --task the task's `tracker.observed_at`) is younger than <s> seconds
#   --background       start it detached and return at once; its output goes to
#                      <state dir>/.refresh.log. Never blocks the caller
#   --no-forge         read the tracker only; every branch keeps the change it had, and a review
#                      task the verdict it had
#
# Reads only through the seams (tracker.sh, forge.sh); writes only through `baton-hook state
# refresh` (hooks/run), which owns the active rule, the counts and the file format. A read that
# fails leaves that part as it was. A full refresh is single-flight per context: one already
# running makes another a no-op.
#
# Prints one JSON object: baton-hook's result (`result: refreshed`, `tasks`, `active`,
# `dropped`, `problems`: the parts of single tasks that did not parse and were skipped), or `{"result": "fresh"|"running"|"started"|"skipped", "why": …}`.
# Exit status: 0 refreshed or nothing to do; 1 could not run (no context, the task list or the
# task could not be read, the write failed).
#
# Without the baton-hook binary there is nowhere to write: it says so (`skipped`) and reads
# nothing. BATON_STATE_REFRESH=off makes every refresh a `skipped` no-op (tests that are not
# about it).
#
# Requires: jq.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TRK="$HERE/tracker.sh"
FORGE="$HERE/forge.sh"
RUN="$HERE/../hooks/run"

_die() { echo "state: $*" >&2; exit 1; }
_say() { jq -cn --arg r "$1" --arg w "${2:-}" '{result: $r} + (if $w == "" then {} else {why: $w} end)'; }

CTX_SRC=""; CTX_TMP=""
while [ $# -gt 0 ]; do
  case "$1" in
    --context) [ $# -ge 2 ] || _die "option '$1' needs a value"; CTX_SRC="$2"; shift 2 ;;
    --context-tmp) [ $# -ge 2 ] || _die "option '$1' needs a value"; CTX_SRC="$2"; CTX_TMP="$2"; shift 2 ;;
    -h|--help) sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) _die "unknown option '$1'" ;;
    *) break ;;
  esac
done
VERB="${1:-}"; [ $# -gt 0 ] && shift
[ "$VERB" = refresh ] || _die "usage: state.sh [--context <file|->] refresh [--context <name>] [--task <id>] [--if-older <seconds>] [--background] [--no-forge]"

TASK=""; IF_OLDER=""; BG=""; NO_FORGE=""; BY_NAME=""
while [ $# -gt 0 ]; do
  case "$1" in
    --context) [ -n "${2:-}" ] || _die "option '$1' needs a value"; BY_NAME="$2"; shift 2 ;;
    --task) [ -n "${2:-}" ] || _die "option '$1' needs a value"; TASK="$2"; shift 2 ;;
    --if-older) [[ "${2:-}" =~ ^[0-9]{1,9}$ ]] || _die "--if-older needs a number of seconds"; IF_OLDER="$2"; shift 2 ;;
    --background) BG=1; shift ;;
    --no-forge) NO_FORGE=1; shift ;;
    *) _die "unknown option '$1'" ;;
  esac
done
command -v jq >/dev/null 2>&1 || _die "jq is not installed"

[ "${BATON_STATE_REFRESH:-}" = off ] && { _say skipped "BATON_STATE_REFRESH=off"; exit 0; }

# --- the context ------------------------------------------------------------------------------
if [ "$CTX_SRC" = - ]; then CTX="$(cat)"
elif [ -n "$CTX_SRC" ]; then CTX="$(cat "$CTX_SRC" 2>/dev/null)" || _die "cannot read context '$CTX_SRC'"
elif [ -n "$BY_NAME" ]; then
  CTX="$(BATON_CONTEXT="$BY_NAME" "$HERE/resolve-context.sh" 2>/dev/null)" || CTX=""
  [ "$(jq -r '.name // empty' <<<"$CTX" 2>/dev/null)" = "$BY_NAME" ] || _die "no context named '$BY_NAME'"
else CTX="$("$HERE/resolve-context.sh" 2>/dev/null)" || CTX=""
fi
[ -n "$CTX_TMP" ] && rm -f "$CTX_TMP"
jq -e 'type == "object"' >/dev/null 2>&1 <<<"$CTX" || _die "no context resolved"
NAME="$(jq -r '.name // empty' <<<"$CTX")"
[[ "$NAME" =~ ^[a-z0-9][a-z0-9-]*$ ]] || _die "the context has no usable name ('$NAME')"

# --- the binary that writes -------------------------------------------------------------------
# The same lookup as hooks/run, which runs it: without one there is nowhere to write, so read
# nothing.
BIN=""
for b in "${BATON_HOOK_BIN:-}" "$HOME/.cargo/bin/baton-hook"; do
  [ -n "$b" ] && [ -x "$b" ] && { BIN="$b"; break; }
done
[ -n "$BIN" ] || BIN="$(command -v baton-hook 2>/dev/null)" || BIN=""
[ -n "$BIN" ] || { _say skipped "no baton-hook binary (baton:doctor installs it)"; exit 0; }

SD="${XDG_STATE_HOME:-$HOME/.local/state}"; [ -n "$SD" ] || SD="$HOME/.local/state"
SD="$SD/baton/contexts/$NAME"
(umask 077; mkdir -p "$SD") || _die "cannot create $SD"

# --- fresh enough? ----------------------------------------------------------------------------
if [ -n "$IF_OLDER" ]; then
  if [ -n "$TASK" ]; then
    # The file name is the encoded id (state.md, "File names"); ids that need no encoding only.
    F=""; [[ "$TASK" =~ ^[A-Za-z0-9-][A-Za-z0-9.-]*$ ]] && F="$SD/tasks/$TASK.json"
    Q='.tracker.observed_at'
  else
    F="$SD/context.json"; Q='.tasks.observed_at'
  fi
  if [ -n "$F" ] && [ -r "$F" ]; then
    AT="$(jq -r "$Q // empty | sub(\"\\\\.[0-9]+\"; \"\") | fromdateiso8601" "$F" 2>/dev/null)" || AT=""
    if [[ "$AT" =~ ^[0-9]+$ ]] && [ $(( $(date +%s) - AT )) -lt "$IF_OLDER" ]; then
      _say fresh "refreshed less than ${IF_OLDER}s ago"; exit 0
    fi
  fi
fi

# --- detached? --------------------------------------------------------------------------------
if [ -n "$BG" ]; then
  CF="$(mktemp "$SD/.refresh.ctx.XXXXXX")" || _die "cannot write to $SD"
  printf '%s' "$CTX" >"$CF"
  ARGS=(--context-tmp "$CF" refresh)
  [ -n "$TASK" ] && ARGS+=(--task "$TASK")
  [ -n "$NO_FORGE" ] && ARGS+=(--no-forge)
  nohup bash "$0" "${ARGS[@]}" </dev/null >"$SD/.refresh.log" 2>&1 &
  _say started "in the background; output in $SD/.refresh.log"
  exit 0
fi

# --- one at a time ----------------------------------------------------------------------------
LOCK="$SD/.refresh.running"
if [ -z "$TASK" ]; then
  . "$(cd "$(dirname "$0")" && pwd)/lib-lock.sh"
  if ! _lock_take "$LOCK"; then
    P="$(cat "$LOCK/pid" 2>/dev/null)"
    [ -n "$P" ] || { sleep 0.2; P="$(cat "$LOCK/pid" 2>/dev/null)"; }   # taken, its pid not written yet
    if [[ "$P" =~ ^[0-9]+$ ]] && kill -0 "$P" 2>/dev/null; then
      _say running "another refresh (pid $P) is under way"; exit 0
    fi
    rm -rf "$LOCK"; _lock_take "$LOCK" || { _say running "another refresh just started"; exit 0; }
  fi
fi
TMPD="$(mktemp -d "${TMPDIR:-/tmp}/baton-refresh.XXXXXX")" || _die "cannot make a temp directory"
trap 'rm -rf "$TMPD"; [ -z "$TASK" ] && rm -rf "$LOCK"' EXIT
CTXF="$TMPD/context"; printf '%s' "$CTX" >"$CTXF"
OWNER="$(jq -r '.github.owner // empty' <<<"$CTX")"

_T() { "$TRK" --context "$CTXF" "$@" 2>/dev/null </dev/null; }
_F() { "$FORGE" --context "$CTXF" "$@" 2>/dev/null </dev/null; }
_W() { "$RUN" state refresh --context "$NAME" "$@"; }

# _changes <branches json>: one {repo, branch, change} line per branch with a change request the
# forge answered for. Exit 3 from the forge is "none" (change: null); any other failure leaves the
# branch out, so it keeps the change it had.
_changes() {
  local e repo branch pr url wt sel fr c rc
  while IFS= read -r e; do
    [ -n "$e" ] || continue
    repo="$(jq -r '.repo // ""' <<<"$e")"; branch="$(jq -r '.branch // ""' <<<"$e")"
    pr="$(jq -r '.pr // "" | tostring' <<<"$e")"; url="$(jq -r '.pr_url // ""' <<<"$e")"
    wt="$(jq -r '.worktree // ""' <<<"$e")"
    sel=();
    if [ -n "$url" ]; then sel=("$url")
    elif [ -n "$pr" ] && [ -n "$wt" ] && [ -d "$wt" ]; then sel=("$pr" --dir "$wt")
    elif [ -n "$pr" ] && [ -n "$OWNER" ] && [ -n "$repo" ]; then
      fr="$(_F repo-resolve --owner "$OWNER" --name "${repo##*/}" | jq -r '.repo // empty' 2>/dev/null)"
      [ -n "$fr" ] && sel=("$pr" --repo "$fr")
    fi
    [ "${#sel[@]}" -gt 0 ] || continue
    c="$(_F change-get "${sel[@]}" --with checks,reviews)"; rc=$?
    if [ "$rc" -eq 0 ] && jq -e 'type == "object"' >/dev/null 2>&1 <<<"$c"; then
      jq -cn --arg r "$repo" --arg b "$branch" --argjson c "$c" '{repo: $r, branch: $b, change: $c}'
    elif [ "$rc" -eq 3 ]; then
      jq -cn --arg r "$repo" --arg b "$branch" '{repo: $r, branch: $b, change: null}'
    fi
  done < <(jq -c '.[] | select(((.pr // "") | tostring) != "" or (.pr_url // "") != "")' <<<"$1")
}

# _review <leaf> <task json>: the verdict of `pr-review.sh rank` for a task labelled pr-review, as
# {pending, why, state, pushed_since, author}; nothing for any other task, and nothing when rank
# fails (the part keeps what it had). <task json> is the task read in full (get-many), since the
# PR link lives in its description. rank reads the forge itself, through the same context file.
_review() {
  local full="$2" ranked
  jq -e '(.labels // []) | index("pr-review")' >/dev/null 2>&1 <<<"$full" || return 0
  ranked="$("$HERE/pr-review.sh" rank --context "$CTXF" 2>/dev/null <<<"[$full]")" || return 0
  jq -ce 'select(type == "array" and length == 1) | .[0]
    | select(.review_pending | IN("yes", "no", "unknown"))
    | {pending: .review_pending, why: (.review_why // null), state: (.review_state // null),
       pushed_since: (.review_pushed_since // null), author: (.review_author // null)}' <<<"$ranked" 2>/dev/null
}

# _read <ids…>: every task named, with its decisions and branches, in ONE tracker call
# (`get-many`; references/tracker.md): a JSON array of {id, task, decisions?, branches?}, ids the
# tracker does not have left out. Fails as a whole, and then every part it would have given keeps
# what it had. One call rather than three per task is the point: each tracker read can be a
# process holding the tracker's lock, so a per-task fan-out stalled every other reader (jbh-3pif).
_read() { _T get-many --with decisions,branches "$@"; }

# _task <leaf> <fallback get json|""> <read json|"">: one bundle entry from the task's get-many
# entry (<read>), else the fallback object (the list's). A part whose read failed is null; a
# backend that keeps no decision records gives [] for them.
_task() {
  local leaf="$1" get="$2" rd="$3" dec=null br=null ch rv
  if [ -n "$rd" ]; then
    get="$(jq -c '.task' <<<"$rd")"
    dec="$(jq -c '.decisions // [] | if type == "array" then . else null end' <<<"$rd")"
    br="$(jq -c '.branches // null | if type == "array" then . else null end' <<<"$rd")"
  fi
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"${get:-null}" || get=null
  ch='[]'
  if [ -z "$NO_FORGE" ] && [ "$br" != null ]; then ch="$(_changes "$br" | jq -cs .)" || ch='[]'; fi
  rv=""
  if [ -z "$NO_FORGE" ] && [ "$get" != null ]; then rv="$(_review "$leaf" "$get")" || rv=""; fi
  [ -n "$rv" ] || rv=null
  jq -cn --arg l "$leaf" --argjson g "$get" --argjson d "$dec" --argjson b "$br" --argjson c "$ch" \
    --argjson r "$rv" \
    '{leaf: $l, get: $g, decisions: $d, branches: $b, changes: $c} + (if $r == null then {} else {review: $r} end)'
}

# _above <starts file> <known file>: the tasks above <starts> (a JSON array of task objects) that
# neither they nor <known> (another) hold, read with one `get-many` per generation, as a JSON array:
# what the writer needs to walk each task's ancestors (state.md, "tracker"). An unreadable one is
# left out, which ends that walk there.
_above() {
  local starts="$1" known="$2" extra='[]' tried='[]' miss got round
  for round in $(seq 1 16); do
    miss="$(jq -rn --slurpfile s "$starts" --slurpfile k "$known" --argjson x "$extra" --argjson t "$tried" '
      ($s[0]) as $s | (($k[0] + $s + $x) | map(select(type == "object" and (.id | type) == "string")) | map({key: .id, value: .}) | from_entries) as $m
      | [ $s[] | select(type == "object") | {p: .parent, n: 0}
          | until(.p == null or .p == "" or $m[.p] == null or .n > 16; {p: $m[.p].parent, n: (.n + 1)})
          | .p | select(. != null and . != "" and $m[.] == null) | . as $id
          | select(($t | index($id)) == null) ] | unique | .[]')" || break
    [ -n "$miss" ] || break
    tried="$(jq -c --arg m "$miss" '. + ($m | split("\n") | map(select(. != "")))' <<<"$tried")"
    # A bash array would do, but zsh-safe word handling is not needed here: ids carry no spaces.
    # shellcheck disable=SC2086
    got="$(_T get-many $miss)" || continue
    jq -e 'type == "array"' >/dev/null 2>&1 <<<"$got" || continue
    extra="$(jq -c --argjson g "$got" '. + [$g[] | select((.task | type) == "object") | .task + {id: .id}]' <<<"$extra")"
  done
  printf '%s' "$extra"
}

# --- one task ---------------------------------------------------------------------------------
if [ -n "$TASK" ]; then
  RD="$(_read "$TASK")" && jq -e 'type == "array"' >/dev/null 2>&1 <<<"$RD" \
    || _die "task $TASK could not be read"
  RD="$(jq -c --arg id "$TASK" '[.[] | select(.id == $id)][0] // empty' <<<"$RD")"
  [ -n "$RD" ] || _die "task $TASK could not be read"
  ENTRY="$(_task "$TASK" "" "$RD")" || _die "could not assemble $TASK"
  [ "$(jq -r '.get == null' <<<"$ENTRY")" = false ] || _die "task $TASK could not be read"
  jq -c '[.get]' <<<"$ENTRY" >"$TMPD/starts"; echo '[]' >"$TMPD/known"
  ABOVE="$(_above "$TMPD/starts" "$TMPD/known")" || ABOVE='[]'
  jq -c --argjson a "$ABOVE" '{tasks: [.], ancestors: $a}' <<<"$ENTRY" >"$TMPD/bundle"
  OUT="$(_W --task "$TASK" <"$TMPD/bundle")" || _die "the state write failed: $OUT"
  printf '%s\n' "$OUT"
  exit 0
fi

# --- the whole context ------------------------------------------------------------------------
LIST="$(_T list --status active)" \
  && jq -e 'type == "array" and all(.[]; type == "object" and (.id | type) == "string")' >/dev/null 2>&1 <<<"$LIST" \
  || _die "the task list could not be read; nothing was written"
WHO="$(_T whoami)"; RC=$?
if [ "$RC" -eq 0 ] && jq -e 'type == "object"' >/dev/null 2>&1 <<<"$WHO"; then :
elif [ "$RC" -eq 4 ]; then WHO=null          # asked; this tracker cannot say
else WHO=""                                  # the read failed: keep what the file has
fi
printf '%s' "$LIST" >"$TMPD/list"
PLAN="$(jq -c '{list: .}' "$TMPD/list" | _W --plan)" || _die "could not plan the refresh: $PLAN"

jq -r '.fetch[]' <<<"$PLAN" >"$TMPD/fetch"
READ='[]'
if [ -s "$TMPD/fetch" ]; then
  # shellcheck disable=SC2046
  READ="$(_read $(cat "$TMPD/fetch"))" && jq -e 'type == "array"' >/dev/null 2>&1 <<<"$READ" \
    || { echo "state: the tasks could not be read; their decisions and branches keep what they had" >&2; READ='[]'; }
fi
: >"$TMPD/tasks"
while IFS= read -r LEAF; do
  [ -n "$LEAF" ] || continue
  GET="$(jq -c --arg id "$LEAF" '[.[] | select(.id == $id)][0] // empty' "$TMPD/list")"
  RD="$(jq -c --arg id "$LEAF" '[.[] | select(.id == $id)][0] // empty' <<<"$READ")"
  _task "$LEAF" "$GET" "$RD" >>"$TMPD/tasks" || echo "state: could not read $LEAF; it keeps what it had" >&2
done <"$TMPD/fetch"

jq -cs 'map(.get)' "$TMPD/tasks" >"$TMPD/starts"
ABOVE="$(_above "$TMPD/starts" "$TMPD/list")" || ABOVE='[]'
jq -cs --slurpfile list "$TMPD/list" --arg who "$WHO" --argjson above "$ABOVE" '
  {list: $list[0], tasks: ., ancestors: $above} + (if $who == "" then {} else {whoami: ($who | fromjson)} end)' \
  "$TMPD/tasks" >"$TMPD/bundle" || _die "could not assemble the refresh"
OUT="$(_W <"$TMPD/bundle")" || _die "the state write failed: $OUT"
printf '%s\n' "$OUT"
