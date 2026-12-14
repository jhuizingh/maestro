#!/usr/bin/env bash
# baton — the task tracker seam. ONE dispatch point; the backend is chosen here and nowhere else.
#
# Every skill, script and hook that needs to read or write a task goes through this script. None
# of them may invoke `bd` (or any other backend tool) directly — the single exception is
# `baton:beads`, which IS the beads backend's own audit skill and says so.
#
#   tracker.sh [--context <file|->] [--tracker <dir>] [--type <name>] <verb> [args...]
#
# The full contract — the verb set, the shapes that cross the seam, the branch registry, and
# what a new backend must implement — lives in references/tracker.md. This header covers only
# what dispatching itself does.
#
# WHY THIS EXISTS. `task_tracking.type` shipped in the first context.yaml and was never
# dispatched on: fourteen skills read `task_tracking.dir` and ran `bd`, so the declared extension
# point did nothing and each new skill added more direct calls. It also gives the branch registry
# somewhere to live that is not beads-specific.
#
# BACKEND SELECTION, in order:
#   1. --type <name>            explicit; only baton:configure needs it (no context exists yet)
#   2. .task_tracking.type      from the resolved context
#   3. beads                    the default, so an old context with no `type` keeps working
#
# The backend is `scripts/tracker/<type>.sh`, invoked with BATON_TRACKER_DIR exported. A backend
# is NOT sourced — it runs as its own process, so a backend cannot corrupt a caller's shell and
# an `exit` inside it means what it says.
#
# EXIT STATUS is part of the contract:
#   0  the verb succeeded
#   1  usage error, unknown verb, unreadable context, missing backend
#   3  NOT FOUND — the id does not exist in this tracker
#   4  UNSUPPORTED — this backend does not implement this verb
#   5  CLOSED — the task is closed and the verb refuses a closed task without -f/--force
#      (today: `state`). Nothing was changed; a warning on stderr says what was refused.
# 3, 4 and 5 are separated from 1 because a caller may reasonably continue past each. Collapsing
# them into "it failed" is how "no such bead in this context" becomes an error report.
#
# ON $BEADS_DIR. Callers used to `export BEADS_DIR=...` after resolving the context, and
# baton:beads Step 2 exists because an ambient BEADS_DIR silently redirects every `bd` write with
# no error. Going through this seam removes that class of bug: the tracker directory is resolved
# here and handed to the backend explicitly, which pins it per invocation. A caller does not need
# to export anything.
#
# Requires: jq (yq only via resolve-context.sh).

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BACKEND_DIR="$HERE/tracker"
DEFAULT_TYPE=beads

CTX_SRC=""
TRACKER_DIR=""
TYPE=""

_die() { echo "tracker: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --context) CTX_SRC="${2:-}";     shift 2 || _die "option '$1' needs a value" ;;
    --tracker) TRACKER_DIR="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --type)    TYPE="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    -h|--help) sed -n '2,45p' "$0"; echo; echo "See references/tracker.md for the verb set."; exit 0 ;;
    --) shift; break ;;
    -*) _die "unknown option '$1'" ;;
    *) break ;;
  esac
done

[ $# -ge 1 ] || _die "no verb given (try --help, or see references/tracker.md)"

# --- resolve the context, but only when something still needs it ------------------------------
# --type and --tracker together fully determine the dispatch, so baton:configure can set up a
# tracker before any context exists. Resolving anyway would fail there for no reason. An explicit
# --context is always read, though: the backend's own settings (beads' bd_bin and bd_version) come
# from it too, and a caller that hands one over expects all of it to apply.
_context_json() {
  if [ "$CTX_SRC" = "-" ]; then cat
  elif [ -n "$CTX_SRC" ]; then cat "$CTX_SRC" 2>/dev/null
  else
    local r="${CLAUDE_PLUGIN_ROOT:-}" resolver=""
    [ -n "$r" ] && resolver="$r/scripts/resolve-context.sh"
    [ -x "${resolver:-}" ] || resolver="$HERE/resolve-context.sh"
    [ -x "$resolver" ] || return 0
    "$resolver" 2>/dev/null || true
  fi
}

CTX=""
if [ -z "$TYPE" ] || [ -z "$TRACKER_DIR" ] || [ -n "$CTX_SRC" ]; then
  # AN EXPLICIT --context IS STRICT. A caller passing one is asserting it has the context in
  # hand, so an unreadable file or a non-JSON stream is a usage error (exit 1), not something to
  # shrug off. Swallowing it left TRACKER_DIR empty and the verb ran on anyway — surfacing as
  # exit 3 "no such task", a confident answer about a tracker that was never opened.
  if [ -n "$CTX_SRC" ] && [ "$CTX_SRC" != "-" ] && [ ! -r "$CTX_SRC" ]; then
    _die "context file '$CTX_SRC' is not readable"
  fi
  CTX="$(_context_json)"
  # ONE jq pass reads everything dispatch needs from the context: whether it is JSON at all, the
  # type, the directory, the backend's task_tracking block and the context's name. Each jq is a
  # process (~25 ms), and this used to be four of them on every call, whatever the backend.
  # Fields are separated by RS; control characters are stripped from the scalars so none can
  # forge a separator, and the config block is compact JSON, which has none.
  PARSED="$(jq -rj 'def c: tostring | gsub("[[:cntrl:]]"; " ");
                    [ (.task_tracking.type // "" | c), (.task_tracking.dir // "" | c),
                      (.task_tracking // {} | tojson), (.name // "" | c) ] | join("\u001e")' \
            <<<"$CTX" 2>/dev/null)" || PARSED=""
  if [ -z "$PARSED" ]; then
    # Auto-resolution stays tolerant: baton:configure runs `--type beads init <dir>` before any
    # context exists, and that must not need one. The backend refuses to touch a tracker it has
    # no directory for, so a silently-failed resolve still cannot misdirect a read or a write.
    [ -z "$CTX_SRC" ] || _die "context from '$CTX_SRC' is not valid JSON"
    CTX=""
  else
    IFS=$'\036' read -r P_TYPE P_DIR P_CONFIG P_NAME <<<"$PARSED"
    [ -n "$TYPE" ] || TYPE="$P_TYPE"
    [ -n "$TRACKER_DIR" ] || TRACKER_DIR="$P_DIR"
  fi
fi

[ -n "$TYPE" ] || TYPE="$DEFAULT_TYPE"
case "$TRACKER_DIR" in "~") TRACKER_DIR="$HOME" ;; "~/"*) TRACKER_DIR="$HOME/${TRACKER_DIR#\~/}" ;; esac

# A type is a filename here, so it must not be able to escape the backend directory. Contexts are
# the user's own files, but a validated-elsewhere assumption is not a check.
case "$TYPE" in
  *[!a-z0-9-]*|"") _die "invalid task_tracking.type '$TYPE' (want lowercase letters, digits, '-')" ;;
esac

BACKEND="$BACKEND_DIR/$TYPE.sh"
if [ ! -r "$BACKEND" ]; then
  echo "tracker: no backend for task_tracking.type '$TYPE' (looked for $BACKEND)." >&2
  echo "tracker: implemented backends: $(cd "$BACKEND_DIR" 2>/dev/null && ls -1 *.sh 2>/dev/null \
        | grep -v '^lib-' | sed 's/\.sh$//' | tr '\n' ' ')" >&2
  echo "tracker: see references/tracker.md to add one." >&2
  exit 1
fi

export BATON_TRACKER_DIR="$TRACKER_DIR"
export BATON_TRACKER_TYPE="$TYPE"
# The whole task_tracking block, as JSON, for the backend's OWN keys (beads: bd_bin, bd_version).
# Passed through opaquely so that this dispatcher never learns a backend's settings — the same
# reason it never learns a backend's tool. `{}` when no context resolved.
BATON_TRACKER_CONFIG="{}"
[ -n "$CTX" ] && [ -n "${P_CONFIG:-}" ] && BATON_TRACKER_CONFIG="$P_CONFIG"
export BATON_TRACKER_CONFIG
export BATON_TRACKER_LIB="$BACKEND_DIR"

# WRITE-THROUGH. After a write verb succeeds, the task's file in baton's state directory
# (references/state.md) is brought up to what the tracker shows now: its `tracker` part from `get`,
# plus `decisions` after a decision verb and `branches` after a registry verb. Done here, once, so
# every backend and every caller (skills, relay replay, a frontend's answer) gets it, and no
# caller has to remember. The state is a view, not a record: a failed state write is reported on
# stderr and never changes the verb's output or exit status. Without the baton-hook binary
# `hooks/run` skips it silently. Skipped with no resolved context (nothing names the directory),
# and when BATON_STATE_WRITE_THROUGH=off (tests that are not about it).
_write_through() { # $1 = verb, $2 = the verb's output, then the verb's args
  local verb="$1" out="$2"; shift 2
  [ "${BATON_STATE_WRITE_THROUGH:-}" = off ] && return 0
  [ -n "$CTX" ] || return 0
  local cname leaf parts get dec="" br="" res
  cname="${P_NAME:-}"
  [ -n "$cname" ] || return 0
  case "$verb" in
    create) leaf="$(printf '%s' "$out" | tail -1 | tr -d '[:space:]')" ;;
    *) leaf="${1:-}" ;;
  esac
  [ -n "$leaf" ] || return 0
  # One read where the backend can (get-many: the task and the part the verb touched together),
  # else get plus decisions or list-branches.
  local with="" many rc
  case "$verb" in
    decide|reply|resolve) with=decisions ;;
    record-branch|update-branch|rename-branch) with=branches ;;
  esac
  many="$(bash "$BACKEND" get-many "$leaf" ${with:+--with} ${with:+"$with"} </dev/null 2>/dev/null)"; rc=$?
  if [ "$rc" -eq 0 ] && jq -e 'type == "array" and length == 1' >/dev/null 2>&1 <<<"$many"; then
    get="$(jq -c '.[0].task' <<<"$many")"
    [ "$with" = decisions ] && dec="$(jq -c '.[0].decisions // empty' <<<"$many")"
    [ "$with" = branches ] && br="$(jq -c '.[0].branches // empty' <<<"$many")"
  else
    get="$(bash "$BACKEND" get "$leaf" </dev/null 2>/dev/null)" || get=""
    case "$with" in
      decisions) dec="$(bash "$BACKEND" decisions "$leaf" --all </dev/null 2>/dev/null)" || dec="" ;;
      branches) br="$(bash "$BACKEND" list-branches "$leaf" </dev/null 2>/dev/null)" || br="" ;;
    esac
  fi
  [ -n "$get$dec$br" ] || { echo "tracker: state write-through for $leaf skipped: could not read it back" >&2; return 0; }
  parts=()
  [ -n "$get" ] && parts+=(--tracker "$get")
  [ -n "$dec" ] && parts+=(--decisions "$dec")
  [ -n "$br" ] && parts+=(--branches "$br")
  res="$("$HERE/../hooks/run" state observe </dev/null --context "$cname" --leaf "$leaf" "${parts[@]}" 2>&1 >/dev/null)" && return 0
  # A binary older than this plugin has no `observe`: skipped silently, as with no binary at all.
  # baton:doctor reports the stale binary; repeating it on every tracker write would be noise.
  case "$res" in *"unknown state verb 'observe'"*) return 0 ;; esac
  echo "tracker: state write-through for $leaf failed (the $verb itself succeeded): ${res:-no detail}" >&2
  return 0
}

# STORE UPKEEP, KICKED AFTER WRITES (jbh-nnz4). Writes and pulls are what make a store slow to
# open (beads: the embedded-Dolt journal every bd process replays), so they are what triggers
# `upkeep --if-due --settle`: detached, every descriptor redirected so no caller's `$(...)` waits
# on it, and cheap when not due (a stat, no backend tool). --settle lets the backend wait for a
# burst of writes to finish, so the burst costs one upkeep. A backend without the verb exits 4 and
# nothing happens. Each run that did something, or failed, is appended to the upkeep log.
# BATON_TRACKER_UPKEEP=off disables the kick (tests that are not about it).
_upkeep_kick() {
  [ "${BATON_TRACKER_UPKEEP:-}" = off ] && return 0
  local log="${XDG_STATE_HOME:-$HOME/.local/state}/baton/upkeep/upkeep.log"
  (
    out="$(bash "$BACKEND" upkeep --if-due --settle 2>&1)"; rc=$?
    case "$rc:$out" in 0:*'"ran": false'*|4:*) exit 0 ;; esac
    mkdir -p "${log%/*}" 2>/dev/null || exit 0
    printf '%s %s rc=%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$TRACKER_DIR" "$rc" \
      "$(printf '%s' "$out" | tr '\n' ' ')" >>"$log" 2>/dev/null
  ) </dev/null >/dev/null 2>&1 &
  return 0
}

# Runs a write verb, then writes it through. Output and exit status are the verb's own.
_write() { # $1 = verb, then its args
  local verb="$1" out rc; shift
  out="$(bash "$BACKEND" "$verb" "$@")"; rc=$?
  [ -n "$out" ] && printf '%s\n' "$out"
  [ "$rc" -eq 0 ] && { _write_through "$verb" "$out" "$@"; _upkeep_kick; }
  return "$rc"
}

WRITE_VERBS=" create update claim close reopen label-add label-remove link note state record-branch update-branch rename-branch decide reply resolve "

# RELAY MODE: a session that cannot push its tracker still applies each write locally, and also
# records it on a relay branch for a machine that can push to apply. See tracker-relay.sh.
RELAY="$HERE/tracker-relay.sh"
case "$WRITE_VERBS" in
  *" $1 "*)
    if [ -x "$RELAY" ] && "$RELAY" active; then
      VERB="$1"; shift
      ARGS=()
      # A decision id is minted HERE in relay mode, so the recorded op carries it and the replay on
      # the applying machine creates the same decision (later replies in the relay name it).
      if [ "$VERB" = decide ]; then
        case " $* " in
          *" --id "*) ;;
          *) H="$(od -An -N4 -tx1 /dev/urandom 2>/dev/null | tr -d ' \n')"
             [ -n "$H" ] || H="$(printf '%04x%04x' "$RANDOM" "$RANDOM")"
             set -- "$@" --id "d${H:0:7}" ;;
        esac
      fi
      # Record the text, not a path or stdin that only exists on this machine.
      while [ $# -gt 0 ]; do
        if [ "$VERB" = update ] && [ "$1" = --description-file ] && [ $# -ge 2 ]; then
          if [ "$2" = - ]; then D="$(cat)"; else D="$(cat "$2" 2>/dev/null)" || _die "update: cannot read --description-file '$2'"; fi
          ARGS+=(--description "$D"); shift 2
        else
          ARGS+=("$1"); shift
        fi
      done
      OUT="$(bash "$BACKEND" "$VERB" ${ARGS[@]+"${ARGS[@]}"})"; RC=$?
      [ -n "$OUT" ] && printf '%s\n' "$OUT"
      if [ "$RC" -eq 0 ]; then
        _write_through "$VERB" "$OUT" ${ARGS[@]+"${ARGS[@]}"}
        _upkeep_kick
        "$RELAY" record --tracker "$TRACKER_DIR" --result "$OUT" -- "$VERB" ${ARGS[@]+"${ARGS[@]}"} \
          || echo "tracker: WARNING this $VERB was applied locally but NOT relayed — it will be lost when this session ends" >&2
      fi
      exit "$RC"
    fi
    _write "$@"
    exit $?
    ;;
esac

# get-many, COMPOSED WHEN A BACKEND LACKS IT. The verb exists so a backend can answer many tasks,
# with their decisions and branches, in one round trip (beads: one bd process instead of up to six
# per task). Its answer is fully defined by get, decisions --all and list-branches, so a backend
# that exits 4 gets it built from those here, exactly, and a caller never needs a fallback path.
# A part a backend cannot give (exit 4) is left out of that entry, as the verb itself would.
if [ "$1" = get-many ]; then
  OUT="$(bash "$BACKEND" "$@")"; RC=$?
  [ "$RC" -eq 4 ] || { [ -n "$OUT" ] && printf '%s\n' "$OUT"; exit "$RC"; }
  shift
  WITH=""; IDS=()
  while [ $# -gt 0 ]; do
    case "$1" in
      --with) WITH="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
      -*) _die "get-many: unknown option '$1'" ;;
      *) IDS+=("$1"); shift ;;
    esac
  done
  for W in ${WITH//,/ }; do
    case "$W" in decisions|branches) ;; *) _die "get-many: --with takes decisions and/or branches (got '$W')" ;; esac
  done
  SEEN=" "
  RES="$(for ID in ${IDS[@]+"${IDS[@]}"}; do
    case "$SEEN" in *" $ID "*) continue ;; esac
    SEEN="$SEEN$ID "
    T="$(bash "$BACKEND" get "$ID" </dev/null)"; RC=$?
    [ "$RC" -eq 3 ] && continue
    [ "$RC" -eq 0 ] || _die "get-many: get $ID failed"
    E="$(jq -c --arg id "$ID" '{id: $id, task: .}' <<<"$T")" || _die "get-many: get $ID was not JSON"
    case ",$WITH," in *,decisions,*)
      D="$(bash "$BACKEND" decisions "$ID" --all </dev/null)"; RC=$?
      if [ "$RC" -eq 0 ]; then E="$(jq -c --argjson d "$D" '. + {decisions: $d}' <<<"$E")" || _die "get-many: decisions of $ID were not JSON"
      elif [ "$RC" -ne 4 ]; then _die "get-many: decisions $ID failed"; fi ;;
    esac
    case ",$WITH," in *,branches,*)
      B="$(bash "$BACKEND" list-branches "$ID" </dev/null)"; RC=$?
      if [ "$RC" -eq 0 ]; then E="$(jq -c --argjson b "$B" '. + {branches: $b}' <<<"$E")" || _die "get-many: branches of $ID were not JSON"
      elif [ "$RC" -ne 4 ]; then _die "get-many: list-branches $ID failed"; fi ;;
    esac
    printf '%s\n' "$E"
  done)" || exit 1
  jq -cs . <<<"$RES"
  exit $?
fi

# A sync moves the store (a pull merges the remote's commits in), so it kicks upkeep too.
if [ "$1" = sync ]; then
  bash "$BACKEND" "$@"; RC=$?
  [ "$RC" -eq 0 ] && _upkeep_kick
  exit "$RC"
fi

exec bash "$BACKEND" "$@"
