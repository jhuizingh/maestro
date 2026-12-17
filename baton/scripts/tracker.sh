#!/usr/bin/env bash
# baton — the task tracker seam. ONE dispatch point; the backend is chosen here and nowhere else.
#
# Every skill, script and hook that needs to read or write a task goes through this script. None
# of them may invoke `bd` (or any other backend tool) directly — the single exception is
# `baton:beads`, which IS the beads backend's own audit skill and says so.
#
#   tracker.sh [--context <file|->] [--tracker <dir>] [--type <name>] [--fresh] <verb> [args...]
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
# READ CACHE. Read verbs are answered from a per-machine cache while it is fresh (--fresh, or
# BATON_TRACKER_CACHE=off, reads the backend); every write through this seam invalidates it. See
# "THE READ CACHE" below and references/tracker.md, "Keeping the store fast".
#
# Requires: jq (yq only via resolve-context.sh).

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BACKEND_DIR="$HERE/tracker"
DEFAULT_TYPE=beads

CTX_SRC=""
TRACKER_DIR=""
TYPE=""
FRESH=""

_die() { echo "tracker: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --context) CTX_SRC="${2:-}";     shift 2 || _die "option '$1' needs a value" ;;
    --tracker) TRACKER_DIR="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --type)    TYPE="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --fresh)   FRESH=1; shift ;;
    -h|--help) sed -n '2,50p' "$0"; echo; echo "See references/tracker.md for the verb set."; exit 0 ;;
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

# THE READ CACHE (jbh-j8az). Many sessions read one tracker at once: fermata refreshes, every
# session's hooks, status and resume. An embedded store (beads) admits one process at a time, so
# with ~11 sessions every read queued behind the others (one `get` took 20 s at 3% CPU), and even
# a lone read is a backend process (0.25-1.5 s). Reads far outnumber writes, and every write on
# this machine comes through this file, so the dispatcher can serve read verbs from a cache it
# invalidates itself. Done here, once, so every backend and every caller gets it.
#
#   WHAT     READ_VERBS below. An answer is cached with its stdout, stderr and exit status, and only
#            for exit 0 or 3 (a definite answer: found, or not found). `whoami` is not cached (it
#            reads the environment, not the store), nor is anything else.
#   WHERE    ${XDG_CACHE_HOME:-~/.cache}/baton/tracker/<type>-<dir>/, per tracker and per machine.
#            A cache, not state: deleting it at any time is safe. Never in the tracker's own dir.
#   VALID    while (a) the generation it was read under is still current and (b) it is younger
#            than BATON_TRACKER_CACHE_TTL seconds (default 60).
#   GENERATION  a token in <cache>/gen, replaced after every write verb, `sync`, `init` and
#            `bootstrap`, whatever the cache setting of the process doing it. A read takes the
#            token BEFORE it asks the backend, so a read that overlapped a write is stored under
#            the old token and never served. Writes made on other machines arrive here only
#            through `sync` (a pull), so they invalidate too.
#   THE TTL  bounds what the generation cannot see: a write made around this seam (`bd` by hand,
#            baton:beads) and answers that move with the clock (beads' `ready` hides deferred
#            tasks until their date). A backend stamp of the store was measured and rejected:
#            on beads a plain `bd show` rewrites the Dolt manifest and grows its journal, so no
#            file under the store stays still across a read.
#   SINGLE FLIGHT  concurrent misses on one key wait for the first (a `.lock` directory holding
#            its pid) instead of all queueing on the store; a dead holder's lock is taken over,
#            and a waiter gives up after BATON_TRACKER_CACHE_WAIT seconds (default 120) and reads
#            the backend itself.
#   BYPASS   --fresh (before the verb) reads the backend and refreshes the entry;
#            BATON_TRACKER_CACHE=off reads the backend and leaves the cache alone.
# Any failure to read or write the cache just means asking the backend, as before.
READ_VERBS=" get get-many list ready children deps label-list decisions list-branches "
# Keyed by the tracker's physical path, so two spellings of one tracker (a symlink, /var and
# /private/var) share one cache, and a write through either invalidates both. No cache for a
# tracker directory that does not exist.
CACHE_DIR=""; CACHE_TRACKER=""
if [ -n "$TRACKER_DIR" ]; then
  CACHE_TRACKER="$(cd "$TRACKER_DIR" 2>/dev/null && pwd -P)" || CACHE_TRACKER=""
  [ -n "$CACHE_TRACKER" ] \
    && CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/baton/tracker/$TYPE-${CACHE_TRACKER//[^A-Za-z0-9.-]/_}"
fi
CACHE_TTL="${BATON_TRACKER_CACHE_TTL:-60}"; case "$CACHE_TTL" in ''|*[!0-9]*) CACHE_TTL=60 ;; esac
CACHE_WAIT="${BATON_TRACKER_CACHE_WAIT:-120}"; case "$CACHE_WAIT" in ''|*[!0-9]*) CACHE_WAIT=120 ;; esac

_now() { if [ -n "${EPOCHSECONDS:-}" ]; then printf '%s' "$EPOCHSECONDS"; else date +%s; fi; }

# The cache directory for this tracker, created on first use. Its `dir` file holds the tracker's
# physical path: two paths that flatten to one name never share entries.
_cache_ready() {
  [ -n "$CACHE_DIR" ] || return 1
  local d=""
  [ -r "$CACHE_DIR/dir" ] && IFS= read -r d <"$CACHE_DIR/dir"
  [ "$d" = "$CACHE_TRACKER" ] && return 0
  [ -n "$d" ] && return 1
  mkdir -p "$CACHE_DIR" 2>/dev/null && chmod 700 "$CACHE_DIR" 2>/dev/null || return 1
  printf '%s\n' "$CACHE_TRACKER" >"$CACHE_DIR/dir" 2>/dev/null || return 1
  # A new tracker cache is the moment to drop those of trackers that no longer exist (a moved
  # tracker, a test's scratch one), so the directory stays as long as this machine's trackers.
  local o od
  for o in "${CACHE_DIR%/*}"/*/; do
    o="${o%/}"; od=""
    [ "$o" = "$CACHE_DIR" ] && continue
    [ -r "$o/dir" ] && IFS= read -r od <"$o/dir"
    [ -n "$od" ] && [ ! -e "$od" ] && rm -rf "$o" 2>/dev/null
  done
  return 0
}

# Replace the generation. Called after anything that may have changed the store.
_cache_bump() {
  _cache_ready || return 0
  local tmp="$CACHE_DIR/.gen.$$.$RANDOM"
  printf '%s.%s.%s.%s\n' "$(_now)" "$$" "$RANDOM" "$RANDOM" >"$tmp" 2>/dev/null \
    && mv -f "$tmp" "$CACHE_DIR/gen" 2>/dev/null || rm -f "$tmp" 2>/dev/null
  return 0
}

# AN ENTRY is one file: line 1 `v1 <generation> <epoch> <exit status>`, line 2 the key, line 3 the
# backend's stderr (`\` and newlines escaped, so it is one line), then its stdout byte for byte.
# Only the three header lines are parsed: the body (a `list` can be 700 KB) is never held in a
# shell variable, where bash's pattern operators would make splitting it quadratic.

# Serve entry $1 when it is valid for key $KEY under generation $GEN, setting C_RC; otherwise
# print nothing and return 1.
_cache_serve() {
  local meta key err v g t rc age
  [ -r "$1" ] || return 1
  {
    IFS= read -r meta && IFS= read -r key && IFS= read -r err || return 1
    [ "$key" = "$KEY" ] || return 1
    read -r v g t rc <<<"$meta"
    [ "$v" = v1 ] && [ "$g" = "$GEN" ] || return 1
    case "$t" in ''|*[!0-9]*) return 1 ;; esac
    case "$rc" in 0|3) ;; *) return 1 ;; esac
    age=$(( $(_now) - t ))
    [ "$age" -ge 0 ] && [ "$age" -lt "$CACHE_TTL" ] || return 1
    # `read` leaves a regular file's offset just past the header. Once the body has started it is
    # served, even if the reader goes away mid-way: a second answer must never follow it.
    cat; true
  } <"$1" || return 1
  [ -n "$err" ] && printf '%b\n' "$err" >&2
  C_RC="$rc"
}

# Read the backend, pass its answer on, and store it under the generation taken before the read.
_fill() {
  local outf="$CACHE_DIR/.out.$$.$RANDOM" errf="$CACHE_DIR/.err.$$.$RANDOM" tmp err="" esc
  if ! : >"$outf" 2>/dev/null; then _read "$@"; C_RC=$?; return 0; fi
  ( _read "$@" ) >"$outf" 2>"$errf"; C_RC=$?   # a subshell: the composed get-many may _die
  [ -r "$errf" ] && IFS= read -r -d '' err <"$errf"
  while [ "${err%$'\n'}" != "$err" ]; do err="${err%$'\n'}"; done
  cat "$outf"
  [ -n "$err" ] && printf '%s\n' "$err" >&2
  case "$C_RC" in
    0|3)
      esc="${err//\\/\\\\}"; esc="${esc//$'\n'/\\n}"
      tmp="$CACHE_DIR/.tmp.$$.$RANDOM"
      { printf 'v1 %s %s %s\n%s\n%s\n' "$GEN" "$(_now)" "$C_RC" "$KEY" "$esc" && cat "$outf"; } >"$tmp" 2>/dev/null \
        && mv -f "$tmp" "$ENTRY" 2>/dev/null || rm -f "$tmp" 2>/dev/null
      ;;
  esac
  rm -f "$outf" "$errf" 2>/dev/null
  return 0
}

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
  _cache_bump   # even when it failed: a failed write may still have changed something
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
      _cache_bump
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
_get_many() {
  local OUT RC WITH IDS SEEN RES ID T E D B W
  OUT="$(bash "$BACKEND" "$@")"; RC=$?
  [ "$RC" -eq 4 ] || { [ -n "$OUT" ] && printf '%s\n' "$OUT"; return "$RC"; }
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
  done)" || return 1
  jq -cs . <<<"$RES"
}

# A read verb, from the backend.
_read() {
  if [ "$1" = get-many ]; then _get_many "$@"; return; fi
  bash "$BACKEND" "$@"
}

# A sync moves the store (a pull merges the remote's commits in), so it kicks upkeep too, and
# invalidates the read cache: this is how other machines' writes reach it.
if [ "$1" = sync ]; then
  bash "$BACKEND" "$@"; RC=$?
  _cache_bump
  [ "$RC" -eq 0 ] && _upkeep_kick
  exit "$RC"
fi

case "$READ_VERBS" in
  *" $1 "*) ;;
  *)
    case "$1" in
      init|bootstrap) bash "$BACKEND" "$@"; RC=$?; _cache_bump; exit "$RC" ;;
    esac
    exec bash "$BACKEND" "$@"
    ;;
esac

# ---- a read verb, through the cache (THE READ CACHE, above) ----------------------------------
if [ "${BATON_TRACKER_CACHE:-}" = off ] || ! _cache_ready; then
  _read "$@"; exit $?
fi
# The key quotes every argument, so it is unambiguous and holds no newline. The file name is the
# key made safe, or its checksum when long; the key itself is stored in the entry and compared,
# so two keys that share a name only ever miss.
printf -v KEY '%q ' "$@"
NAME="${KEY% }"; NAME="${NAME// /,}"; NAME="${NAME//[^A-Za-z0-9.,-]/_}"
if [ "${#NAME}" -gt 120 ]; then
  NAME="$(printf '%s' "$KEY" | cksum)"; NAME="h${NAME// /-}"
fi
ENTRY="$CACHE_DIR/$NAME"
LOCK="$CACHE_DIR/.$NAME.lock"
GEN=none; [ -r "$CACHE_DIR/gen" ] && IFS= read -r GEN <"$CACHE_DIR/gen"; GEN="${GEN:-none}"
C_RC=1

if [ -n "$FRESH" ]; then _fill "$@"; exit "$C_RC"; fi
_cache_serve "$ENTRY" && exit "$C_RC"

# A miss. One process per key reads the backend; the others wait for its entry.
. "${BACKEND_DIR%/*}/lib-lock.sh" 2>/dev/null || { _fill "$@"; exit "$C_RC"; }
WAITED=0
while :; do
  if _lock_take "$LOCK"; then
    trap 'rm -rf "$LOCK"' EXIT
    # The previous holder may have stored its answer between our last look and taking the lock.
    _cache_serve "$ENTRY" && exit "$C_RC"
    _fill "$@"
    rm -rf "$LOCK"; trap - EXIT
    exit "$C_RC"
  fi
  sleep 0.1; WAITED=$((WAITED + 1))
  _cache_serve "$ENTRY" && exit "$C_RC"
  HOLDER=""; [ -r "$LOCK/pid" ] && IFS= read -r HOLDER <"$LOCK/pid"
  if [ -n "$HOLDER" ] && ! kill -0 "$HOLDER" 2>/dev/null; then
    rm -rf "$LOCK"; continue      # its reader died: take the lock over
  fi
  [ -d "$LOCK" ] || continue      # released without a usable entry (another generation): our turn
  if [ "$WAITED" -ge $((CACHE_WAIT * 10)) ]; then
    _fill "$@"; exit "$C_RC"
  fi
done
