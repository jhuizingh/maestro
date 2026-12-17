#!/usr/bin/env bash
# baton — the `beads` tracker backend. Selected by task_tracking.type: beads (also the default).
#
# Invoked by scripts/tracker.sh, never directly by a skill. The verb set, the normalized shapes
# and the branch registry model are documented in references/tracker.md; this file implements
# them for `bd` and explains only the beads-specific parts.
#
# BEADS_DIR IS PINNED ON EVERY CALL, from $BATON_TRACKER_DIR. An ambient BEADS_DIR silently
# redirects `bd` — `-C` and `cd` do not win against it and nothing warns you — which is the
# footgun baton:beads Step 2 exists to catch. Every invocation here goes through _bd(), which
# sets it explicitly, so no caller has to remember and no ambient value can leak in.
#
# THREE bd BEHAVIOURS THIS FILE ABSORBS, so no caller ever meets them again:
#
#   1. `bd show --json` emits a single-element ARRAY, not an object (bd 1.1.0). A bare `.status`
#      makes jq exit 5, and with stderr discarded a `// "unknown"` default never fires — that
#      produced an empty status on every cleanup run, silently killing two of its buckets. `get`
#      returns a bare object.
#   2. `bd show` on an unknown id fails like any other error. Here it exits 3 (NOT FOUND), which
#      a caller can act on without pattern-matching an error message.
#   3. `bd label list` prints a bulleted human list on stdout. `--json` gives a clean array, so
#      that is what `label-list` uses; callers get JSON and never parse bullets.
#
# WHICH bd, AND WHICH VERSION, ARE PER CONTEXT. Two trackers on one machine can need different bd
# versions: a newer bd migrates a tracker's schema on first use (forking its Dolt history from
# every writer still on the old version), and an older bd refuses a migrated one with "schema
# version mismatch". So the context names its binary and pins its version:
#
#   task_tracking.bd_bin      the binary to run (default `bd`): a name on PATH, or a path
#   task_tracking.bd_version  the exact bd version every writer of this tracker runs
#
# Every invocation goes through _bd(), which runs $BD_BIN — never a bare `bd`. A binary NEWER than
# the pin is refused outright, because running it is precisely what migrates the tracker; an older
# one is only reported (by `health`), since the tracker itself refuses what it cannot read. The
# whole task_tracking block arrives as JSON in $BATON_TRACKER_CONFIG, so tracker.sh never has to
# know these keys exist.
#
# Requires: bd (or task_tracking.bd_bin), jq.

set -uo pipefail

_die()  { echo "tracker[beads]: $*" >&2; exit 1; }
_unsup() { echo "tracker[beads]: verb '$1' is not supported by this backend" >&2; exit 4; }

command -v jq >/dev/null 2>&1 || _die "jq is not installed"

# --- the configured binary and its pin ---------------------------------------------------------
_cfg() { printf '%s' "${BATON_TRACKER_CONFIG:-}" | jq -r --arg k "$1" '.[$k] // empty' 2>/dev/null; }
BD_BIN="$(_cfg bd_bin)"; BD_BIN="${BD_BIN:-bd}"
case "$BD_BIN" in "~/"*) BD_BIN="$HOME/${BD_BIN#\~/}" ;; esac
BD_PIN="$(_cfg bd_version)"; BD_PIN="${BD_PIN#v}"

# The version a bd binary reports: "bd version 1.3.1 (c1c4b642a)" -> 1.3.1. Empty if it won't say.
# Run with NO tracker in reach (BEADS_DIR unset, cwd /): this is how a possibly-too-new binary is
# vetted, so it must not be able to open — and migrate — any database while being asked. (bd 1.3.1
# `version` does not open one; that is not a promise every future bd will keep.)
_bd_version_of() {
  ( cd / && env -u BEADS_DIR "$1" version 2>/dev/null ) | awk '$1 == "bd" && $2 == "version" { sub(/^v/, "", $3); print $3; exit }'
}

# 0 when version $1 sorts strictly after $2. Pre-release suffixes sort before their release
# (1.3.2-rc.1 < 1.3.2), which is what `sort -V` does not do on its own, so they are compared on
# the numeric part first.
_newer() {
  [ "$1" != "$2" ] || return 1
  local a="${1%%-*}" b="${2%%-*}"
  if [ "$a" = "$b" ]; then
    # Same release: the one WITHOUT a suffix is newer; two suffixes compare with sort -V.
    case "$1" in *-*) ;; *) return 0 ;; esac
    case "$2" in *-*) ;; *) return 1 ;; esac
  fi
  [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)" = "$1" ]
}

# THE VERSION CACHE. Asking a binary its version is a whole bd process (0.16-0.43s measured,
# jbh-amqd), and the guard asked on every invocation — so a loop of N tracker calls paid N extra
# processes for an answer that only changes when the binary does. The answer is cached per binary,
# keyed on its resolved path plus the file it points at (device:inode, mtime, ctime, size,
# following symlinks), so replacing or re-pointing the binary is a miss and asks again. Only the version is
# cached, never the verdict: the pin comparison runs every time, so a wrong binary is still refused
# on a hit. One line per binary in ${XDG_CACHE_HOME:-~/.cache}/baton/bd-versions:
#   <path> TAB <stamp> TAB <version>
# Any failure to read or write the cache just means asking bd, as before.
_bd_version_cache() { printf '%s/baton/bd-versions' "${XDG_CACHE_HOME:-$HOME/.cache}"; }

# The stamp of the file a binary resolves to: device:inode, mtime and ctime to the nanosecond,
# size. Sub-second times because a binary rewritten in place (same inode) within one second, at the
# same size, is otherwise indistinguishable; ctime because it moves on every write and cannot be
# set back. GNU stat first: BSD stat has no -c and fails, while GNU stat accepts -f (filesystem
# status) and would print the wrong thing.
_bin_stamp() {
  stat -L -c '%d:%i|%y|%z|%s' "$1" 2>/dev/null || stat -L -f '%d:%i|%Fm|%Fc|%z' "$1" 2>/dev/null
}

_bd_version_cached() { # $1 = the binary as configured -> its version, from the cache when it can
  local path stamp file v tmp p rest
  path="$(command -v "$1" 2>/dev/null)" || path=""
  case "$path" in /*) ;; *) _bd_version_of "$1"; return ;; esac
  stamp="$(_bin_stamp "$path")" || stamp=""
  [ -n "$stamp" ] || { _bd_version_of "$1"; return; }
  file="$(_bd_version_cache)"
  if [ -r "$file" ]; then
    v="$(awk -F '\t' -v p="$path" -v s="$stamp" '$1 == p && $2 == s { print $3; exit }' "$file")"
    [ -n "$v" ] && { printf '%s\n' "$v"; return; }
  fi
  v="$(_bd_version_of "$1")"
  [ -n "$v" ] || return 0
  printf '%s\n' "$v"
  # Replace this binary's line; written to a temp file and renamed, so a concurrent reader sees
  # the old file or the new one, never half of either.
  mkdir -p "$(dirname "$file")" 2>/dev/null || return 0
  tmp="$(mktemp "$file.XXXXXX" 2>/dev/null)" || return 0
  # Lines for binaries that no longer exist (test stubs, uninstalled versions) are dropped here, so
  # the file stays as long as the list of binaries actually on this machine.
  { if [ -r "$file" ]; then
      while IFS=$'\t' read -r p rest; do
        [ "$p" != "$path" ] && [ -e "$p" ] && printf '%s\t%s\n' "$p" "$rest"
      done <"$file"
    fi
    printf '%s\t%s\t%s\n' "$path" "$stamp" "$v"; } >"$tmp" 2>/dev/null \
    && mv -f "$tmp" "$file" 2>/dev/null || rm -f "$tmp"
  return 0
}

# Refuse a binary newer than the pin. Checked once per invocation, before any verb touches the
# tracker. Unpinned contexts are not checked: there is nothing to compare against.
_guard_version() {
  [ -n "$BD_PIN" ] || return 0
  local v; v="$(_bd_version_cached "$BD_BIN")"
  [ -n "$v" ] || _die "$BD_BIN does not report a version — refusing to run it against a tracker pinned to bd $BD_PIN"
  if _newer "$v" "$BD_PIN"; then
    _die "$BD_BIN is bd $v, newer than this context's pinned bd $BD_PIN — running it would migrate the tracker's schema and fork it from every other writer. Install the pinned release (baton:doctor) or bump the pin for all writers at once."
  fi
}

# EVERY bd call needs a tracker directory, and an EMPTY one is not "use the default" — bd falls
# back to discovering a .beads/ from the current directory. Inside a member repo that carries its
# own tracker (a configuration baton:session-start and baton.zsh both support), that silently
# redirects reads AND writes to the wrong database with no error, which is the exact failure this
# seam claims to have removed. A failed context resolve must therefore stop here, loudly, rather
# than proceed against whatever happens to be under $PWD.
_bd() {
  [ -n "${BATON_TRACKER_DIR:-}" ] \
    || _die "no tracker directory resolved (task_tracking.dir) — refusing to run bd, which would fall back to a .beads/ under \$PWD"
  BEADS_DIR="$BATON_TRACKER_DIR" "$BD_BIN" "$@"
}

VERB="${1:-}"; shift || true
[ -n "$VERB" ] || _die "no verb given"

# `capabilities` MUST ANSWER WITHOUT bd; every other verb requires it up front.
#
# Two things forced this shape, both found by CI (which has no bd installed — exactly the machine
# where it matters). First, baton:doctor calls `capabilities` to learn WHICH tools this backend
# needs, so requiring the tool in order to report the tool is a circle: on a machine without bd,
# doctor would get nothing back and could not say what was missing.
#
# Second, checking lazily inside _bd() is not enough. `get` runs `_bd show … 2>/dev/null || exit
# 3`, so a "bd is not installed" death was swallowed and reported as NOT FOUND — a missing tool
# masquerading as a definite answer about a task that is actually fine. That is precisely the
# conflation the rest of this file exists to prevent, so the check belongs here, before any verb
# can bury it.
#
# THE TRACKER DIRECTORY IS CHECKED HERE FOR THE SAME REASON. `get` runs
# `OUT="$(_bd show … 2>/dev/null)" || exit 3`, so a death inside _bd() is swallowed by the
# command substitution and re-reported as NOT FOUND — a missing *tracker* masquerading as a
# definite answer about a task. Checking up front is the only place it cannot be buried.
# `init` and `bootstrap` are exempt: they take the directory as a positional and check it
# themselves, which is how baton:configure creates a tracker before any context exists.
#
# `health` and `install-tool` are exempt too: reporting a missing or wrong bd, and installing the
# right one, are their whole job, so they cannot require it first.
case "$VERB" in
  capabilities|health|install-tool) ;;
  init|bootstrap)
    command -v "$BD_BIN" >/dev/null 2>&1 || _die "$BD_BIN is not installed (baton:doctor can install it)"
    _guard_version
    ;;
  *)
    command -v "$BD_BIN" >/dev/null 2>&1 || _die "$BD_BIN is not installed (baton:doctor can install it)"
    [ -n "${BATON_TRACKER_DIR:-}" ] \
      || _die "no tracker directory resolved (task_tracking.dir is empty or the context did not resolve)"
    _guard_version
    ;;
esac

# --- normalization ----------------------------------------------------------------------------
# bd's statuses happen to line up with baton's closed vocabulary today. Mapping them explicitly
# anyway is the point of a seam: an unrecognized status becomes `unknown`, never a silent `open`.
# cleanup-verdict.sh treats "the lookup failed" and "the task is open" completely differently, so
# collapsing them is how a lookup failure turns into a confident wrong verdict.
#
# bd 1.1.0's full status set is: open, in_progress, blocked, deferred, closed, pinned, hooked
# (`bd list --status <bogus>` prints it). The seam's closed vocabulary has no deferred/pinned/
# hooked, so they map to `open` — they are all non-terminal states, and `open` is both the honest
# reading ("still outstanding") and the fail-safe one (an open task blocks cleanup from removing
# a worktree). They must NOT fall through to `unknown`: downstream, `unknown` means the LOOKUP
# FAILED — cleanup-verdict.sh prints "[bead lookup FAILED — state unknown]" — so a deferred bead
# would be reported as a broken tracker on every cleanup and status run.
# shellcheck source=./lib-state.sh
. "${BATON_TRACKER_LIB:-$(cd "$(dirname "$0")" && pwd)}/lib-state.sh"

_NORM_STATUS_DEF='
  def norm_status:
    if . == "open" then "open"
    elif . == "in_progress" then "in_progress"
    elif . == "blocked" then "blocked"
    elif . == "closed" then "closed"
    elif . == "deferred" or . == "pinned" or . == "hooked" then "open"
    else "unknown" end;'

# The declared state lives in bd issue metadata, key `baton_state`, as a JSON string: metadata
# comes back on `list`, so a listing carries every task's state with no per-task call.
_NORMALIZE="$_NORM_STATUS_DEF$_STATE_NORM_DEF"'
  {
    id:                  (.id // ""),
    title:               (.title // ""),
    description:         (.description // ""),
    acceptance_criteria: (.acceptance_criteria // ""),
    notes:               (.notes // ""),
    status:              ((.status // "unknown") | norm_status),
    priority:            (.priority // null),
    type:                (.issue_type // null),
    assignee:            (.assignee // null),
    labels:              (.labels // []),
    parent:              (.parent // null),
    external_ref:        ((.external_ref // "") | if . == "" then null else . end),
    created_at:          (.created_at // null),
    updated_at:          (.updated_at // null),
    closed_at:           (.closed_at // null),
    close_reason:        (.close_reason // null),
    state:               ((.metadata // {}).baton_state // null | norm_state)
  }'

# bd emits a single-element array from `show`, and plain arrays elsewhere. Both are handled here
# rather than at fourteen call sites.
_one()  { jq "if type==\"array\" then (.[0] // {}) else . end | $_NORMALIZE"; }
_many() { jq "if type==\"array\" then . else [.] end | map($_NORMALIZE)"; }

# EDGE TYPES ARE TRANSLATED, NOT PASSED THROUGH. bd's vocabulary is
# blocks|tracks|related|parent-child|discovered-from; the seam's is
# blocks|parent-child|relates-to|discovered-from. The two overlap but are not the same, so both
# directions map explicitly here. Anything bd grows that the seam has no name for reads as
# `relates-to` — the seam's "there is an edge, but not a structural one" value, which no caller
# acts on. That is a deliberate catch-all for edge TYPE, not the `unknown` rule for status: an
# unrecognized status must never be guessed, because callers branch on it.
_EDGES="$_NORM_STATUS_DEF"'
  def norm_edge:
    if . == "related" then "relates-to"
    elif . == "blocks" or . == "parent-child" or . == "discovered-from" then .
    else "relates-to" end;
  map({ id:        (.id // ""),
        title:     (.title // ""),
        status:    ((.status // "unknown") | norm_status),
        type:      ((.dependency_type // "related") | norm_edge),
        direction: $dir })'

# --- registry ---------------------------------------------------------------------------------
# The registry lives in bd comments. Not the `notes` field: notes are one long prose blob that
# humans write in and baton:start reads, and interleaving machine records there would corrupt
# something a person maintains by hand. Comments are a separate, per-entry, timestamped stream —
# and the same substrate jira and github-issues would use, which is why the fold is shared.
_reg_comments_json() { # $1 = id -> [{text, created_at}, ...]
  _bd comments "$1" --json 2>/dev/null | jq -c 'if type=="array" then . else [] end
    | map({text: (.text // ""), created_at: (.created_at // "")})'
}

_reg_comment_add() { # $1 = id, $2 = text
  _bd comment "$1" "$2" >/dev/null 2>&1 || _die "could not add a registry comment to $1"
}

# shellcheck source=./lib-registry.sh
. "${BATON_TRACKER_LIB:-$(cd "$(dirname "$0")" && pwd)}/lib-registry.sh"

# Who `claim` assigns to: bd's own actor rule ($BEADS_ACTOR, then git user.name, then $USER),
# with git read in the tracker's repo so its local config wins, as it does for bd there.
# Prints {user, source}; fails when none is known.
_whoami() {
  local U="${BEADS_ACTOR:-}" SRC=BEADS_ACTOR
  if [ -z "$U" ]; then
    U="$(git -C "$(dirname "$BATON_TRACKER_DIR")" config user.name 2>/dev/null || git config --global user.name 2>/dev/null)"
    SRC="git user.name"
  fi
  [ -n "$U" ] || { U="${USER:-}"; SRC=USER; }
  [ -n "$U" ] || return 1
  jq -n --arg u "$U" --arg s "$SRC" '{user:$u, source:$s}'
}

# Decisions share the comment stream with the registry; lib-decisions.sh needs these two for the
# needs-decision bookkeeping that decide and resolve do.
_label_add()    { _bd label add "$1" "$2" >/dev/null 2>&1; }
_label_remove() { _bd label remove "$1" "$2" >/dev/null 2>&1; }
# shellcheck source=./lib-decisions.sh
. "${BATON_TRACKER_LIB:-$(cd "$(dirname "$0")" && pwd)}/lib-decisions.sh"

# --- store upkeep -----------------------------------------------------------------------------
# WHY (jbh-nnz4). An embedded-Dolt tracker appends every write, and every pull, to a chunk journal
# (`.dolt/noms/` + 32 `v`s). With bd 1.3.1, ANY journal makes every bd process slow to open,
# whatever its size: measured on a 330 MB store, a scratch copy gave `bd show` 0.26 s with no
# journal and 1.52 s after ONE write (84 KB of journal), flat up to 16 writes (780 KB) and 10 MB.
# The time is spent before bd prints anything, and bd's --readonly does not avoid it. A GC folds
# the journal into table files and takes the next open back to 0.25 s, with the Dolt history
# untouched (same head, same 6072 commits). A light GC (1.4 s) clears the penalty as well as a
# full one (2.4 s). Reads far outnumber writes (fermata refreshes, hooks, status), so one GC after
# each burst of writes repays itself within two reads. tracker.sh kicks `upkeep --if-due --settle`
# in the background after every write: it waits for the writes to go quiet, then folds.
#
# What runs: `bd gc --skip-decay --force`, plus `--full` at most once a day to reclaim space.
#   --skip-decay  never deletes issues (decay drops closed issues older than 90 days)
#   --full        collects every storage generation; the light pass skips what survived earlier GCs
#   bd 1.3.1's gc compact phase only REPORTS the commit count. History is never rewritten here.
#   Never swap in `bd compact` or `bd flatten`: the tracker syncs to a remote other writers share.
#
# Stamps and lock live per tracker in baton's state home, never in the tracker's own (git) dir.
_UPKEEP_JOURNAL="vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv"
_upkeep_home() {
  local key
  key="$(printf '%s' "$BATON_TRACKER_DIR" | cksum | awk '{print $1}')"
  printf '%s/baton/upkeep/beads-%s' "${XDG_STATE_HOME:-$HOME/.local/state}" "$key"
}
_fsize()  { stat -c %s "$1" 2>/dev/null || stat -f %z "$1" 2>/dev/null || echo 0; }
_fmtime() { stat -c %Y "$1" 2>/dev/null || stat -f %m "$1" 2>/dev/null || echo 0; }
_journals() { # every embedded database's noms dir; none when the tracker is not embedded
  local d
  for d in "$BATON_TRACKER_DIR"/embeddeddolt/*/.dolt/noms; do [ -d "$d" ] && printf '%s\n' "$d"; done
}
# Total journal bytes. Empty when the tracker is not embedded (a Dolt server keeps its own store,
# which bd's gc does not reach from here); 0 for a database with no journal file (just GC'd).
_journal_bytes() {
  local d n=0 any=""
  while IFS= read -r d; do
    any=1
    [ -f "$d/$_UPKEEP_JOURNAL" ] && n=$((n + $(_fsize "$d/$_UPKEEP_JOURNAL")))
  done < <(_journals)
  [ -n "$any" ] && printf '%s' "$n"
}
_journal_mtime() { # newest journal write, epoch seconds; 0 when there is none
  local d m newest=0
  while IFS= read -r d; do
    [ -f "$d/$_UPKEEP_JOURNAL" ] || continue
    m="$(_fmtime "$d/$_UPKEEP_JOURNAL")"; [ "$m" -gt "$newest" ] && newest="$m"
  done < <(_journals)
  printf '%s' "$newest"
}
# task_tracking.upkeep: false turns the automatic run off (a forced one still works). Read apart
# from _cfg, whose `// empty` would swallow a false.
_upkeep_on() {
  [ "$(printf '%s' "${BATON_TRACKER_CONFIG:-}" | jq -r 'if .upkeep == false then "off" else "on" end' 2>/dev/null)" != off ]
}
# Never twice inside this many seconds: the backstop against a flurry of writes becoming a flurry
# of GCs (--settle is the main one).
_UPKEEP_MIN_INTERVAL="${BATON_UPKEEP_MIN_INTERVAL:-60}"
# --settle waits until the journal has been quiet this long, but never longer than the cap.
_UPKEEP_QUIET="${BATON_UPKEEP_QUIET:-20}"
_UPKEEP_SETTLE_MAX="${BATON_UPKEEP_SETTLE_MAX:-120}"
# A full GC at most this often.
_UPKEEP_FULL_EVERY="${BATON_UPKEEP_FULL_EVERY:-86400}"

# -> {due, reason, journal_bytes, last_run, last_full}. No bd process: stats and file reads.
_upkeep_check() {
  local jb last full now home due=false reason
  home="$(_upkeep_home)"; now="$(date +%s)"
  last="$(cat "$home.last" 2>/dev/null)"; case "$last" in ''|*[!0-9]*) last="" ;; esac
  full="$(cat "$home.full" 2>/dev/null)"; case "$full" in ''|*[!0-9]*) full="" ;; esac
  jb="$(_journal_bytes)"
  if [ -z "$jb" ]; then reason="not an embedded Dolt store — nothing to fold"
  elif ! _upkeep_on; then reason="automatic upkeep is off (task_tracking.upkeep: false)"
  elif [ "$jb" -eq 0 ]; then reason="no journal to fold"
  elif [ -n "$last" ] && [ $((now - last)) -lt "$_UPKEEP_MIN_INTERVAL" ]; then
    reason="journal $((jb / 1024)) KiB, but the last upkeep was $((now - last))s ago"
  else due=true; reason="journal $((jb / 1024)) KiB to fold"
  fi
  jq -n --argjson due "$due" --arg r "$reason" --arg jb "$jb" --arg last "$last" --arg full "$full" \
    '{due: $due, reason: $r, journal_bytes: (if $jb == "" then null else ($jb|tonumber) end),
      last_run: (if $last == "" then null else ($last|tonumber|todate) end),
      last_full: (if $full == "" then null else ($full|tonumber|todate) end)}'
}

# --- argument helpers -------------------------------------------------------------------------
_need_id() { [ -n "${1:-}" ] || _die "verb '$VERB' needs a task id"; }

case "$VERB" in

  # ============================================================ reading ========================
  get)
    _need_id "${1:-}"
    OUT="$(_bd show "$1" --json 2>/dev/null)" || { echo "tracker[beads]: no such task '$1'" >&2; exit 3; }
    # An empty result is "not found" too: bd exits 0 for some misses, and an empty object would
    # normalize to a task with an empty id and status `unknown` — a confident answer about
    # nothing. Fail closed instead.
    printf '%s' "$OUT" | jq -e 'if type=="array" then (length > 0 and (.[0].id // "") != "")
                                else ((.id // "") != "") end' >/dev/null 2>&1 \
      || { echo "tracker[beads]: no such task '$1'" >&2; exit 3; }
    printf '%s' "$OUT" | _one
    ;;

  get-many)
    # ONE bd process for many tasks, comments included: `bd show <id>… --json --include-comments`
    # returns every found task with its whole comment stream, the substrate both the registry and
    # the decisions fold from. Before this, a refresh of 21 tasks ran ~126 bd processes (get,
    # decisions, list-branches, each with a version probe), and since every bd takes the embedded
    # Dolt lock, everyone else's bd waited behind them (jbh-amqd). Ids go in chunks so a large
    # backlog cannot outgrow an argument list.
    WITH=""; IDS=()
    while [ $# -gt 0 ]; do
      case "$1" in
        --with) WITH="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        -*) _die "get-many: unknown option '$1'" ;;
        *) IDS+=("$1"); shift ;;
      esac
    done
    WANT_DEC=""; WANT_BR=""
    for W in ${WITH//,/ }; do
      case "$W" in
        decisions) WANT_DEC=1 ;;
        branches) WANT_BR=1 ;;
        *) _die "get-many: --with takes decisions and/or branches (got '$W')" ;;
      esac
    done
    [ "${#IDS[@]}" -gt 0 ] || { echo '[]'; exit 0; }
    SHOW=(show --json); [ -n "$WANT_DEC$WANT_BR" ] && SHOW+=(--include-comments)
    RAW="$(mktemp "${TMPDIR:-/tmp}/baton-get-many.XXXXXX")" || _die "cannot make a temporary file"
    trap 'rm -f "$RAW"' EXIT
    I=0
    while [ "$I" -lt "${#IDS[@]}" ]; do
      CHUNK=("${IDS[@]:$I:50}"); I=$((I + 50))
      OUT="$(_bd "${SHOW[@]}" "${CHUNK[@]}" 2>/dev/null)"; RC=$?
      if [ "$RC" -ne 0 ]; then
        # None of the chunk exists: bd exits 1 with an error object. Anything else is a failure,
        # never "not found" — a lock timeout must not read as every task gone.
        printf '%s' "$OUT" | jq -e 'type == "object" and ((.error // "") | test("no issues found"))' >/dev/null 2>&1 \
          || _die "get-many: bd show failed for ${CHUNK[*]}"
        continue
      fi
      printf '%s' "$OUT" | jq -c 'if type == "array" then .[] else . end | select((.id // "") != "")' >>"$RAW" \
        || _die "get-many: bd show returned something that is not JSON"
    done
    # Request order, each id once; ids bd did not find are absent.
    printf '%s\n' "${IDS[@]}" | jq -R . | jq -cs --slurpfile got <(jq -cs . "$RAW") '
      ($got[0] | map({key: .id, value: .}) | from_entries) as $m
      | reduce .[] as $id ([]; if $m[$id] != null and (map(.id) | index($id)) == null
                               then . + [$m[$id]] else . end) | .[]' \
    | while IFS= read -r T; do
        E="$(jq -c "{id: .id, task: ($_NORMALIZE)}" <<<"$T")" || continue
        if [ -n "$WANT_DEC$WANT_BR" ]; then
          C="$(jq -c '.comments // [] | map({text: (.text // ""), created_at: (.created_at // "")})' <<<"$T")"
          [ -n "$WANT_DEC" ] && E="$(jq -c --argjson d "$(_dec_fold <<<"$C")" '. + {decisions: $d}' <<<"$E")"
          [ -n "$WANT_BR" ] && E="$(jq -c --argjson b "$(_reg_fold <<<"$C")" '. + {branches: $b}' <<<"$E")"
        fi
        printf '%s\n' "$E"
      done | jq -cs .
    ;;

  list)
    STATUS=""; LABEL=""; LIMIT=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --status) STATUS="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        --label)  LABEL="${2:-}";  shift 2 || _die "option '$1' needs a value" ;;
        --limit)  LIMIT="${2:-}";  shift 2 || _die "option '$1' needs a value" ;;
        *) _die "list: unknown option '$1'" ;;
      esac
    done
    ARGS=(list --json)
    # `active` is the seam's "every non-closed task": all of bd's non-terminal states, unlimited
    # unless --limit says otherwise (bd's own default is 50, which would cut a backlog silently).
    if [ "$STATUS" = active ]; then
      STATUS="open,in_progress,blocked,deferred,pinned,hooked"
      [ -n "$LIMIT" ] || LIMIT=0
    fi
    [ -n "$STATUS" ] && ARGS+=(--status "$STATUS")
    [ -n "$LABEL" ]  && ARGS+=(--label "$LABEL")
    [ -n "$LIMIT" ]  && ARGS+=(--limit "$LIMIT")
    # `--label` needs `--all` in bd to reach beyond the default status filter; whereami counts
    # ready-for-worktree-delete across closed beads, which is most of them.
    [ -n "$LABEL" ] && [ -z "$STATUS" ] && ARGS+=(--all)
    _bd "${ARGS[@]}" 2>/dev/null | _many
    ;;

  ready)    _bd ready --json 2>/dev/null | _many ;;

  children)
    _need_id "${1:-}"
    _bd children "$1" --json 2>/dev/null | _many
    ;;

  deps)
    _need_id "${1:-}"
    ID="$1"; shift
    DIR=down
    while [ $# -gt 0 ]; do
      case "$1" in --direction) DIR="${2:-down}"; shift 2 || _die "option '$1' needs a value" ;; *) _die "deps: unknown option '$1'" ;; esac
    done
    case "$DIR" in down|up) ;; *) _die "deps: --direction must be down or up (got '$DIR')" ;; esac
    if [ "$DIR" = up ]; then
      _bd dep list "$ID" --direction=up --json 2>/dev/null
    else
      _bd dep list "$ID" --json 2>/dev/null
    fi | jq -c --arg dir "$DIR" "if type==\"array\" then . else [] end | $_EDGES"
    ;;

  label-list)
    _need_id "${1:-}"
    _bd label list "$1" --json 2>/dev/null | jq -c 'if type=="array" then . else [] end'
    ;;

  whoami)
    _whoami || _die "cannot tell who the current user is (no BEADS_ACTOR, git user.name or USER)"
    ;;

  # ============================================================ writing ========================
  create)
    TITLE="${1:-}"; shift || true
    [ -n "$TITLE" ] || _die "create needs a title"
    DESC=""; PARENT=""; LABELS=""; PRIORITY=""; XREF=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --description) DESC="${2:-}";     shift 2 || _die "option '$1' needs a value" ;;
        --external-ref) XREF="${2:-}";    shift 2 || _die "option '$1' needs a value" ;;
        --parent)      PARENT="${2:-}";   shift 2 || _die "option '$1' needs a value" ;;
        --labels)      LABELS="${2:-}";   shift 2 || _die "option '$1' needs a value" ;;
        --priority)    PRIORITY="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        *) _die "create: unknown option '$1'" ;;
      esac
    done
    ARGS=(create "$TITLE" --json)
    [ -n "$DESC" ]     && ARGS+=(-d "$DESC")
    [ -n "$PARENT" ]   && ARGS+=(--parent "$PARENT")
    [ -n "$LABELS" ]   && ARGS+=(--labels "$LABELS")
    [ -n "$PRIORITY" ] && ARGS+=(-p "$PRIORITY")
    [ -n "$XREF" ]     && ARGS+=(--external-ref "$XREF")
    OUT="$(_bd "${ARGS[@]}" 2>/dev/null)" || _die "create failed"
    # Print ONLY the id. A caller capturing `$(tracker.sh create …)` must get something it can
    # use as an id without parsing.
    printf '%s' "$OUT" | jq -r 'if type=="array" then (.[0].id // "") else (.id // "") end' \
      | grep . || _die "create returned no id"
    ;;

  update)
    _need_id "${1:-}"
    ID="$1"; shift
    ARGS=(update "$ID")
    DESC=""; DESC_FILE=""; DESC_SET=no
    while [ $# -gt 0 ]; do
      case "$1" in
        --status)   ARGS+=(--status "${2:-}");   shift 2 || _die "option '$1' needs a value" ;;
        --priority) ARGS+=(--priority "${2:-}"); shift 2 || _die "option '$1' needs a value" ;;
        # An empty value clears it: bd stores the empty string, which `get` reads back as null.
        --external-ref)
          [ $# -ge 2 ] || _die "option '$1' needs a value"
          ARGS+=(--external-ref "$2"); shift 2 ;;
        --title)
          [ -n "${2:-}" ] || _die "update: --title must not be empty"
          ARGS+=(--title "$2"); shift 2 || _die "option '$1' needs a value" ;;
        --description)
          [ "$DESC_SET" = no ] || _die "update: give --description or --description-file, not both"
          DESC="${2:-}"; DESC_SET=yes; shift 2 || _die "option '$1' needs a value" ;;
        --description-file)
          [ "$DESC_SET" = no ] || _die "update: give --description or --description-file, not both"
          DESC_FILE="${2:-}"; DESC_SET=yes; shift 2 || _die "option '$1' needs a value" ;;
        *) _die "update: unknown option '$1'" ;;
      esac
    done
    if [ -n "$DESC_FILE" ]; then
      # `-` is stdin, so a long body can be piped in without shell quoting. Read it here rather
      # than handing bd --body-file: the seam then has ONE rule for what an empty body means,
      # instead of each backend's own (bd needs --allow-empty-description; gh does not care).
      if [ "$DESC_FILE" = - ]; then DESC="$(cat)"
      else
        [ -r "$DESC_FILE" ] || _die "update: cannot read --description-file '$DESC_FILE'"
        DESC="$(cat "$DESC_FILE")"
      fi
    fi
    if [ "$DESC_SET" = yes ]; then
      # REPLACE, never blank. A correction that resolves to nothing is far more likely an unset
      # variable or an empty heredoc than an intent to erase the body — and erasing is not what
      # this flag is for. `note` is the append path; this is the "the text was wrong" path.
      [ -n "$DESC" ] || _die "update: the new description is empty — refusing to blank $ID's body"
      ARGS+=(-d "$DESC")
    fi
    [ ${#ARGS[@]} -gt 2 ] || _die "update needs something to change"
    _bd "${ARGS[@]}" >/dev/null 2>&1 || _die "update of $ID failed"
    ;;

  claim)
    _need_id "${1:-}"
    _bd update "$1" --claim >/dev/null 2>&1 || _die "could not claim $1"
    ;;

  close)
    _need_id "${1:-}"
    ID="$1"; shift
    REASON=""
    while [ $# -gt 0 ]; do
      case "$1" in --reason) REASON="${2:-}"; shift 2 || _die "option '$1' needs a value" ;; *) _die "close: unknown option '$1'" ;; esac
    done
    [ -n "$REASON" ] || _die "close needs --reason (it is the durable record of what was done)"
    _bd close "$ID" --reason "$REASON" >/dev/null 2>&1 || _die "could not close $ID"
    ;;

  reopen)
    _need_id "${1:-}"
    _bd reopen "$1" >/dev/null 2>&1 || _die "could not reopen $1"
    ;;

  label-add)
    _need_id "${1:-}"
    [ -n "${2:-}" ] || _die "label-add needs a label"
    _bd label add "$1" "$2" >/dev/null 2>&1 || _die "could not add label '$2' to $1"
    ;;

  label-remove)
    _need_id "${1:-}"
    [ -n "${2:-}" ] || _die "label-remove needs a label"
    _bd label remove "$1" "$2" >/dev/null 2>&1 || _die "could not remove label '$2' from $1"
    ;;

  link)
    [ -n "${1:-}" ] && [ -n "${2:-}" ] || _die "link needs <from> <to>"
    FROM="$1"; TO="$2"; shift 2
    TYPE=blocks
    while [ $# -gt 0 ]; do
      case "$1" in --type) TYPE="${2:-}"; shift 2 || _die "option '$1' needs a value" ;; *) _die "link: unknown option '$1'" ;; esac
    done
    case "$TYPE" in blocks|parent-child|relates-to|discovered-from) ;;
      *) _die "link: --type must be blocks, parent-child, relates-to or discovered-from" ;;
    esac
    # Translate to bd's own spelling. bd calls this edge `related`, so passing the seam's
    # `relates-to` straight through was rejected by bd on every call — a documented, validated
    # verb that could never once have succeeded.
    case "$TYPE" in relates-to) BD_TYPE=related ;; *) BD_TYPE="$TYPE" ;; esac
    _bd link "$FROM" "$TO" --type "$BD_TYPE" >/dev/null 2>&1 || _die "could not link $FROM -> $TO"
    ;;

  note)
    _need_id "${1:-}"
    [ -n "${2:-}" ] || _die "note needs text"
    _bd note "$1" "$2" >/dev/null 2>&1 || _die "could not add a note to $1"
    ;;

  # ============================================================ state ==========================
  state)
    # Declared state (references/declared-state.md). Validation is lib-state.sh's; storage and the
    # bookkeeping are here. The write lands first, so a failed bookkeeping step never loses it.
    _need_id "${1:-}"
    ID="$1"; shift
    _state_split_force "$@"
    set -- ${STATE_ARGS[@]+"${STATE_ARGS[@]}"}
    [ -n "${1:-}" ] || _die "state needs a state name (one of: $STATE_VALUES, or clear)"
    [ "$1" = clear ] || _state_known "$1" || _die "unknown state '$1' (want one of: $STATE_VALUES, or clear)"
    OUT="$(_bd show "$ID" --json 2>/dev/null)" || { echo "tracker[beads]: no such task '$ID'" >&2; exit 3; }
    CUR="$(printf '%s' "$OUT" | _one)" || _die "could not read $ID"
    [ "$(jq -r .id <<<"$CUR")" = "$ID" ] || { echo "tracker[beads]: no such task '$ID'" >&2; exit 3; }
    [ "$(jq -r .status <<<"$CUR")" != closed ] || [ "$STATE_FORCE" = yes ] || _state_refuse_closed "$ID" "$1"
    PREV="$(jq -r '.state.state // ""' <<<"$CUR")"
    if [ "$1" = clear ]; then
      [ $# -eq 1 ] || _die "state clear takes no options"
      NEW=""
      _bd update "$ID" --unset-metadata baton_state >/dev/null 2>&1 || _die "could not clear the state of $ID"
      echo null
    else
      BATON_STATE_BY_DEFAULT="$(_whoami 2>/dev/null | jq -r '.user // empty')"
      export BATON_STATE_BY_DEFAULT
      OBJ="$(_state_build "$@")" || exit 1
      NEW="$1"
      _bd update "$ID" --set-metadata "baton_state=$OBJ" >/dev/null 2>&1 \
        || _die "could not set the state of $ID (this bd may predate --set-metadata)"
      echo "$OBJ"
    fi
    # Bookkeeping. waiting-on-me and waiting-on-action claim an open task, so it is in somebody's
    # list; leaving
    # waiting-on-me settles the decision, so needs-decision goes with it, unless a decision with
    # an id is still unresolved: only `resolve` settles one of those.
    if { [ "$NEW" = waiting-on-me ] || [ "$NEW" = waiting-on-action ]; } \
       && [ "$(jq -r .status <<<"$CUR")" = open ]; then
      _bd update "$ID" --claim >/dev/null 2>&1 || _die "state set, but could not claim $ID"
    fi
    if [ "$PREV" = waiting-on-me ] && [ "$NEW" != waiting-on-me ] \
       && jq -e '.labels | index("needs-decision")' >/dev/null <<<"$CUR" \
       && [ "$(_dec_list "$ID" | jq 'length' 2>/dev/null || echo 1)" = 0 ]; then
      _bd label remove "$ID" needs-decision >/dev/null 2>&1 \
        || _die "state set, but could not remove needs-decision from $ID"
    fi
    ;;

  # ============================================================ registry =======================
  record-branch)
    _need_id "${1:-}"
    ID="$1"; shift
    REPO=""; BRANCH=""; WT=""; STATUS=open; CREATED=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --repo)     REPO="${2:-}";    shift 2 || _die "option '$1' needs a value" ;;
        --branch)   BRANCH="${2:-}";  shift 2 || _die "option '$1' needs a value" ;;
        --worktree) WT="${2:-}";      shift 2 || _die "option '$1' needs a value" ;;
        --status)   STATUS="${2:-}";  shift 2 || _die "option '$1' needs a value" ;;
        --created)  CREATED="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        *) _die "record-branch: unknown option '$1'" ;;
      esac
    done
    [ -n "$BRANCH" ] || _die "record-branch needs --branch"
    [ -n "$CREATED" ] || CREATED="$(_reg_now)"
    # --new: this starts a fresh epoch for repo+branch, so a re-used branch name cannot inherit
    # a previous worktree's ready/keep_task_open/no_pr_needed. See lib-registry.sh.
    _reg_append --new "$ID" "repo=$REPO" "branch=$BRANCH" "worktree=$WT" \
                            "created=$CREATED" "status=$STATUS"
    ;;

  list-branches)
    _need_id "${1:-}"
    _reg_list "$1"
    ;;

  update-branch)
    _need_id "${1:-}"
    [ -n "${2:-}" ] || _die "update-branch needs a branch"
    ID="$1"; BRANCH="$2"; shift 2
    [ $# -gt 0 ] || _die "update-branch needs at least one field=value"
    _reg_update "$ID" "$BRANCH" "$@"
    ;;

  rename-branch)
    _need_id "${1:-}"
    [ -n "${2:-}" ] && [ -n "${3:-}" ] || _die "rename-branch needs <id> <old-branch> <new-branch>"
    ID="$1"; OLD="$2"; NEW="$3"; shift 3
    REPO=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --repo) REPO="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        *) _die "rename-branch: unknown option '$1'" ;;
      esac
    done
    _reg_rename "$ID" "$OLD" "$NEW" "$REPO"
    ;;

  # ============================================================ decisions ======================
  # Stored as events in the same bd comment stream as the registry; see lib-decisions.sh.
  decide)
    _need_id "${1:-}"
    _bd show "$1" --json >/dev/null 2>&1 || { echo "tracker[beads]: no such task '$1'" >&2; exit 3; }
    _dec_decide "$@"
    ;;
  reply)    _need_id "${1:-}"; _dec_reply "$@" ;;
  resolve)  _need_id "${1:-}"; _dec_resolve "$@" ;;
  decisions)
    _need_id "${1:-}"
    case "${2:-}" in ""|--all) ;; *) _die "decisions: unknown option '$2'" ;; esac
    _dec_list "$1" "${2:-}"
    ;;

  # ============================================================ upkeep ========================
  upkeep)
    MODE=if-due; SETTLE=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --check) MODE=check; shift ;;
        --if-due) MODE=if-due; shift ;;
        --force) MODE=force; shift ;;
        --settle) SETTLE=1; shift ;;
        *) _die "upkeep: unknown option '$1'" ;;
      esac
    done
    CHECK="$(_upkeep_check)" || _die "upkeep: could not check the store"
    [ "$MODE" = check ] && { printf '%s\n' "$CHECK"; exit 0; }
    _ran() { jq -n --argjson ran "$1" --arg r "$2" --arg d "${3:-}" '{ran: $ran, reason: $r, detail: (if $d == "" then null else $d end)}'; }
    if [ "$MODE" = if-due ] && [ "$(jq -r .due <<<"$CHECK")" != true ]; then
      _ran false "not due: $(jq -r .reason <<<"$CHECK")"; exit 0
    fi
    [ -n "$(jq -r '.journal_bytes // empty' <<<"$CHECK")" ] \
      || { _ran false "$(jq -r .reason <<<"$CHECK")"; exit 0; }
    UPK="$(_upkeep_home)"
    mkdir -p "$(dirname "$UPK")" 2>/dev/null || _die "upkeep: cannot create $(dirname "$UPK")"
    # Single flight per tracker. A lock older than an hour is from a run that died.
    . "$(cd "$(dirname "$0")/.." && pwd)/lib-lock.sh"
    if ! _lock_take "$UPK.lock"; then
      if [ -n "$(find "$UPK.lock" -maxdepth 0 -mmin +60 2>/dev/null)" ]; then
        rm -rf "$UPK.lock"; _lock_take "$UPK.lock" || { _ran false "already running"; exit 0; }
      else
        _ran false "already running"; exit 0
      fi
    fi
    trap 'rm -rf "$UPK.lock"' EXIT
    # SETTLE: hold the lock while writes are still landing, so a burst gets one GC, not one each.
    # Later kicks see the lock and leave; their writes are folded by this run, which waits for them.
    if [ -n "$SETTLE" ]; then
      T0="$(date +%s)"
      while :; do
        NOW="$(date +%s)"; M="$(_journal_mtime)"
        [ $((NOW - M)) -ge "$_UPKEEP_QUIET" ] && break
        [ $((NOW - T0)) -ge "$_UPKEEP_SETTLE_MAX" ] && break
        sleep 1
      done
    fi
    FULL_LAST="$(cat "$UPK.full" 2>/dev/null)"; case "$FULL_LAST" in ''|*[!0-9]*) FULL_LAST=0 ;; esac
    FULL=""; [ $(( $(date +%s) - FULL_LAST )) -ge "$_UPKEEP_FULL_EVERY" ] && FULL=--full
    T0="$(date +%s)"
    OUT="$(_bd gc --skip-decay ${FULL:+"$FULL"} --force 2>&1)"; RC=$?
    # bd 1.3.1 only WARNS when its Dolt GC phase fails and can still exit 0, so the summary line
    # is the success signal. No stamp on failure: the next write tries again.
    if [ "$RC" -eq 0 ] && grep -q 'Dolt GC: complete' <<<"$OUT"; then
      date +%s >"$UPK.last"
      [ -n "$FULL" ] && date +%s >"$UPK.full"
      _ran true "$(jq -r .reason <<<"$CHECK")" \
        "${FULL:+full }$(grep -o 'Dolt GC: complete.*' <<<"$OUT" | head -1) in $(( $(date +%s) - T0 ))s; journal now $(( $(_journal_bytes) / 1024 )) KiB"
      exit 0
    fi
    echo "tracker[beads]: upkeep: bd gc failed: $(printf '%s' "$OUT" | tail -1)" >&2
    exit 1
    ;;

  # ============================================================ metadata ======================
  capabilities)
    # `tools` names the CONFIGURED binary, so doctor checks for `bd-iq` on a context that runs
    # bd-iq rather than for a `bd` that context never uses.
    jq -n --arg t "beads" --arg bin "$BD_BIN" '{
      type: $t,
      registry: true,
      registry_substrate: "comments",
      decisions: true,
      tools: [$bin, "jq"],
      update_fields: ["status","priority","title","description","external_ref"],
      verbs: ["get","get-many","list","ready","children","deps","label-list","whoami",
              "create","update","claim","close","reopen",
              "label-add","label-remove","link","note","state",
              "record-branch","list-branches","update-branch","rename-branch",
              "decide","reply","resolve","decisions",
              "capabilities","health","install-tool","upkeep",
              "sync","sync-status","remote","init","bootstrap"]
    }'
    ;;

  health)
    # Is this backend's tool the right one, and can it read the tracker? Always exits 0 with a
    # verdict object; a check that cannot run says so as its own result rather than failing the
    # verb. See references/tracker.md (`health`) for the shape baton:doctor reads.
    CHECKS="[]"
    _check() { # $1 name, $2 ok|warn|fail|skip, $3 detail
      CHECKS="$(jq -c --arg n "$1" --arg s "$2" --arg d "$3" '. + [{name:$n, status:$s, detail:$d}]' <<<"$CHECKS")"
    }
    # Every distinct binary called $1 on PATH, resolved through symlinks. A directory listed twice
    # in PATH, or a symlink to a binary already counted, is one binary, not two.
    _real() { realpath "$1" 2>/dev/null || readlink -f "$1" 2>/dev/null || printf '%s\n' "$1"; }
    _all_on_path() {
      local d IFS=:
      for d in $PATH; do [ -n "$d" ] && [ -x "$d/$1" ] && [ ! -d "$d/$1" ] && _real "$d/$1"; done | awk '!seen[$0]++'
    }

    BIN_PATH="$(command -v "$BD_BIN" 2>/dev/null)"
    V=""; PROBE=yes
    if [ -z "$BIN_PATH" ]; then
      _check tool fail "$BD_BIN is not installed${BD_PIN:+ (this context needs bd $BD_PIN)}"
      PROBE=no
    else
      _check tool ok "$BD_BIN → $BIN_PATH"
      V="$(_bd_version_of "$BD_BIN")"
      if [ -z "$V" ]; then
        _check version fail "$BD_BIN does not report a bd version"
        PROBE=no
      elif [ -z "$BD_PIN" ]; then
        _check version warn "bd $V, but task_tracking.bd_version is not set — whatever bd is on PATH gets used, and a newer one migrates the tracker"
      elif [ "$V" = "$BD_PIN" ]; then
        _check version ok "bd $V (pinned)"
      elif _newer "$V" "$BD_PIN"; then
        _check version fail "bd $V is NEWER than the pinned $BD_PIN — every verb refuses to run it, since it would migrate the tracker"
        # Probing with it is exactly what migrates the tracker, so don't.
        PROBE=no
      else
        _check version fail "bd $V is older than the pinned $BD_PIN"
      fi
    fi

    if [ "$PROBE" = no ]; then
      _check tracker skip "not probed — no usable $BD_BIN at the pinned version"
    elif [ -z "${BATON_TRACKER_DIR:-}" ]; then
      _check tracker skip "no tracker directory resolved (task_tracking.dir)"
    elif [ ! -d "$BATON_TRACKER_DIR" ]; then
      _check tracker fail "$BATON_TRACKER_DIR does not exist (bootstrap it)"
    else
      # BOUNDED. An embedded-Dolt tracker allows one bd process at a time, so the probe blocks for
      # as long as another session's bd holds it — and doctor runs at session start, where a hang
      # is worse than an unknown. No coreutils `timeout` on macOS, so: background it and poll.
      PROBE_FILE="$(mktemp)"
      ( _bd list --limit 1 --json >"$PROBE_FILE" 2>&1 ) & PROBE_PID=$!
      WAITED=0; LIMIT="${BATON_HEALTH_PROBE_TIMEOUT:-20}"
      while kill -0 "$PROBE_PID" 2>/dev/null && [ "$WAITED" -lt "$((LIMIT * 4))" ]; do
        sleep 0.25; WAITED=$((WAITED + 1))
      done
      if kill -0 "$PROBE_PID" 2>/dev/null; then
        pkill -P "$PROBE_PID" 2>/dev/null; kill "$PROBE_PID" 2>/dev/null; wait "$PROBE_PID" 2>/dev/null
        PROBE_RC=124
      else
        wait "$PROBE_PID"; PROBE_RC=$?
      fi
      PROBE_OUT="$(cat "$PROBE_FILE")"; rm -f "$PROBE_FILE"
      if [ "$PROBE_RC" -eq 124 ]; then
        _check tracker warn "probe timed out after ${LIMIT}s — another bd process probably holds the tracker; re-run doctor"
      elif grep -qi "schema version mismatch" <<<"$PROBE_OUT"; then
        _check tracker fail "bd $V cannot read this tracker: $(grep -io -m1 'schema version mismatch[^"]*' <<<"$PROBE_OUT")"
      elif [ "$PROBE_RC" -ne 0 ]; then
        _check tracker fail "bd $V could not read this tracker: $(head -1 <<<"$PROBE_OUT")"
      else
        _check tracker ok "bd $V reads $BATON_TRACKER_DIR"
        # SPEED, so a slow tracker shows up at every doctor run rather than as sessions that feel
        # bogged down (jbh-nnz4). Timed in the poll loop's quarter-second ticks: coarse, and enough
        # to tell 0.3 s from 2 s. The probe also waits behind any other bd holding the store, so a
        # slow reading names both causes.
        SECS="$(awk -v w="$WAITED" 'BEGIN { printf "%.2f", w / 4 }')"
        UPK_NOTE="$(_upkeep_check 2>/dev/null | jq -r '"journal \((.journal_bytes // 0) / 1024 | floor) KiB, last upkeep \(.last_run // "never")"' 2>/dev/null)"
        if [ "$WAITED" -gt "${BATON_HEALTH_SLOW_TICKS:-6}" ]; then
          _check speed warn "a one-row read took ~${SECS}s (want under 1.5s): another session's bd held the store, or it needs upkeep ($UPK_NOTE) — tracker.sh upkeep --force folds the journal"
        else
          _check speed ok "a one-row read took ~${SECS}s ($UPK_NOTE)"
        fi
      fi
    fi

    # Homebrew's beads formula is always the latest bd, so `brew upgrade` alone can move a pinned
    # machine past its pin — the 2026-10-16 incident was a `brew install beads`.
    if command -v brew >/dev/null 2>&1 && brew list --formula beads >/dev/null 2>&1; then
      _check homebrew warn "Homebrew beads is installed ($(brew list --versions beads 2>/dev/null)) — brew always tracks the latest bd; remove it (brew uninstall beads) and use pinned release binaries"
    fi
    # A second binary of the same name means which one runs depends on PATH order.
    DUPES="$(_all_on_path "${BD_BIN##*/}")"
    N="$(grep -c . <<<"$DUPES")"
    if [ "$N" -gt 1 ]; then
      _check duplicates warn "$N different ${BD_BIN##*/} binaries on PATH: $(tr '\n' ' ' <<<"$DUPES")— keep one"
    fi

    jq -n --arg t beads --arg bin "$BD_BIN" --arg v "$V" --arg pin "$BD_PIN" --argjson c "$CHECKS" \
      '{type: $t, tool: $bin, version: (if $v == "" then null else $v end),
        pinned: (if $pin == "" then null else $pin end),
        ok: ([$c[] | select(.status == "fail")] | length == 0), checks: $c}'
    ;;

  install-tool)
    # Install the pinned bd as task_tracking.bd_bin, from the gastownhall/beads GitHub release,
    # verified against that release's checksums.txt. Never Homebrew: `brew install beads` installs
    # whatever is latest, which is the opposite of a pin.
    VERSION="$BD_PIN"; DEST=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --version) VERSION="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
        --dest)    DEST="${2:-}";    shift 2 || _die "option '$1' needs a value" ;;
        *) _die "install-tool: unknown option '$1'" ;;
      esac
    done
    VERSION="${VERSION#v}"
    [ -n "$VERSION" ] || _die "install-tool: no version — set task_tracking.bd_version, or pass --version"
    case "$VERSION" in *[!0-9A-Za-z.-]*) _die "install-tool: '$VERSION' is not a version" ;; esac
    command -v curl >/dev/null 2>&1 || _die "install-tool: curl is not installed"
    # Where it goes: a bd_bin that is a path is installed exactly there; a bare name goes into
    # ~/.local/bin under that name.
    NAME="${BD_BIN##*/}"
    if [ -z "$DEST" ]; then
      case "$BD_BIN" in */*) DEST="${BD_BIN%/*}" ;; *) DEST="$HOME/.local/bin" ;; esac
    fi
    OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
    case "$(uname -m)" in
      x86_64|amd64)  ARCH=amd64 ;;
      arm64|aarch64) ARCH=arm64 ;;
      *) _die "install-tool: unsupported architecture $(uname -m)" ;;
    esac
    ASSET="beads_${VERSION}_${OS}_${ARCH}.tar.gz"
    BASE="${BATON_BEADS_RELEASE_BASE:-https://github.com/gastownhall/beads/releases/download/v$VERSION}"
    WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
    curl -fsSL -o "$WORK/$ASSET" "$BASE/$ASSET"       || _die "install-tool: could not download $BASE/$ASSET"
    curl -fsSL -o "$WORK/checksums.txt" "$BASE/checksums.txt" || _die "install-tool: could not download $BASE/checksums.txt"
    WANT="$(awk -v a="$ASSET" '$2 == a || $2 == "*"a { print $1; exit }' "$WORK/checksums.txt")"
    if command -v shasum >/dev/null 2>&1; then GOT="$(shasum -a 256 "$WORK/$ASSET" | awk '{print $1}')"
    else GOT="$(sha256sum "$WORK/$ASSET" | awk '{print $1}')"; fi
    [ -n "$WANT" ] && [ "$WANT" = "$GOT" ] \
      || _die "install-tool: checksum mismatch for $ASSET (release says ${WANT:-nothing}, download is $GOT) — not installing"
    mkdir -p "$WORK/x" "$DEST" || _die "install-tool: could not create $DEST"
    tar -xzf "$WORK/$ASSET" -C "$WORK/x" bd 2>/dev/null || tar -xzf "$WORK/$ASSET" -C "$WORK/x" ./bd 2>/dev/null \
      || _die "install-tool: $ASSET has no bd binary in it"
    xattr -d com.apple.quarantine "$WORK/x/bd" 2>/dev/null || true
    # Ask the binary itself BEFORE it replaces anything: a release asset that is not the version
    # it is named for must not overwrite a working bd.
    V="$(_bd_version_of "$WORK/x/bd")"
    [ "$V" = "$VERSION" ] || _die "install-tool: $ASSET's binary reports bd ${V:-nothing}, expected $VERSION — not installing"
    install -m 0755 "$WORK/x/bd" "$DEST/$NAME" || _die "install-tool: could not install $DEST/$NAME"
    echo "installed $DEST/$NAME (bd $V)"
    case ":$PATH:" in *":$DEST:"*) ;; *) echo "note: $DEST is not on PATH — add it, or set task_tracking.bd_bin to $DEST/$NAME" ;; esac
    ;;

  sync)
    DIRECTION=pull
    while [ $# -gt 0 ]; do
      case "$1" in
        --pull) DIRECTION=pull; shift ;;
        --push) DIRECTION=push; shift ;;
        *) _die "sync: unknown option '$1'" ;;
      esac
    done
    # Issue state lives in Dolt's own refs, NOT in the tracker repo's git-tracked files — so a
    # clean `git pull` can succeed while `bd show` still returns stale status. This is the sync
    # that actually moves issue data; the caller does the git one separately.
    _bd dolt "$DIRECTION" 2>&1 || _die "bd dolt $DIRECTION failed"
    ;;

  sync-status)
    # How far the local Dolt history and the remote's have diverged, counted against the
    # remote-tracking ref — i.e. as of the last pull or push. No network: call it after a pull.
    #
    # One query, two transports. Server mode answers `bd sql`; embedded mode does not ("not yet
    # supported in embedded mode"), so the same SQL goes to the dolt CLI in the database's own
    # directory. dolt_log() takes literal arguments only, so the remote and branch are read first.
    SHOW="$(_bd dolt show 2>/dev/null)" || _die "sync-status: bd dolt show failed"
    MODE="$(printf '%s\n' "$SHOW" | awk -F': *' '/^ *Mode:/ {print $2; exit}')"
    DB="$(printf '%s\n' "$SHOW" | awk -F': *' '/^ *Database:/ {print $2; exit}')"
    DATA="$(printf '%s\n' "$SHOW" | awk -F': *' '/^ *Data:/ {print $2; exit}')"
    case "$MODE" in
      embedded*)
        command -v dolt >/dev/null 2>&1 \
          || _die "sync-status: the dolt CLI is not installed (needed to read an embedded tracker's history)"
        [ -n "$DB" ] && [ -d "$DATA/$DB/.dolt" ] \
          || _die "sync-status: no Dolt database at '$DATA/$DB'"
        _sql() { ( cd "$DATA/$DB" && dolt sql -r csv -q "$1" ); }
        ;;
      *) _sql() { _bd sql --csv "$1"; } ;;
    esac
    # CSV with a header row; every value below is a single token, so the second line is the value.
    _val() { _sql "$1" 2>/dev/null | sed -n 2p | tr -d '\r'; }
    REMOTE="$(_val "SELECT name FROM dolt_remotes ORDER BY name = 'origin' DESC, name LIMIT 1")"
    [ -n "$REMOTE" ] || _die "sync-status: no remote configured"
    URL="$(_val "SELECT url FROM dolt_remotes WHERE name = '$REMOTE'")"
    BRANCH="$(_val "SELECT active_branch()")"
    [ -n "$BRANCH" ] || _die "sync-status: could not read the active branch"
    REF="remotes/$REMOTE/$BRANCH"
    # A missing ref means this tracker has never pulled or pushed that branch. That is not "in
    # sync", and it is not a count either — so it is an error, and the caller reports unknown.
    AHEAD="$(_val "SELECT COUNT(*) FROM dolt_log('$BRANCH', '--not', '$REF')")"
    BEHIND="$(_val "SELECT COUNT(*) FROM dolt_log('$REF', '--not', '$BRANCH')")"
    for N in "$AHEAD" "$BEHIND"; do
      case "$N" in
        ''|*[!0-9]*) _die "sync-status: could not compare $BRANCH with $REF (has this tracker ever pulled or pushed?)" ;;
      esac
    done
    jq -n --arg remote "$REMOTE" --arg url "$URL" --arg branch "$BRANCH" --arg ref "$REF" \
          --argjson ahead "$AHEAD" --argjson behind "$BEHIND" \
      '{remote: $remote, url: $url, branch: $branch, ref: $ref, ahead: $ahead, behind: $behind}'
    ;;

  remote)
    # Live, never a config comment: bd rewrites sync.remote in .beads/config.yaml silently, so a
    # comment there can sit directly above a line pointing somewhere else entirely. Anything about
    # to push must read the configured value, not the prose. (baton:beads Step 3.)
    OUT="$(_bd dolt remote list 2>/dev/null)" || OUT=""
    # MATCH THE URL, NOT THE COLUMN. With no remote, bd prints the prose "No remotes configured."
    # — whose second whitespace field is "remotes", so a bare `$2` reported a configured remote
    # called "remotes". This verb is what baton:session-start consults BEFORE pulling, so a false
    # "configured" is precisely the wrong direction to fail in. Require something that actually
    # looks like a remote spec: a scheme (`git+ssh://`, `https://`, `file://`) or an scp-style
    # `user@host:path`.
    REMOTE="$(printf '%s\n' "$OUT" \
      | awk '{ for (i=1; i<=NF; i++) if ($i ~ /:\/\// || $i ~ /^[^@[:space:]]+@[^:[:space:]]+:/) { print $i; exit } }')"
    jq -n --arg remote "${REMOTE:-}" --arg raw "$OUT" \
      '{configured: ($remote != ""), remote: $remote, raw: $raw}'
    ;;

  init)
    DIR="${1:-$BATON_TRACKER_DIR}"
    [ -n "$DIR" ] || _die "init needs a directory"
    # `bd init` creates a brand-new, independent Dolt history. Against a project whose tracker
    # already exists elsewhere that makes a SECOND history with no common ancestor — it looks
    # like it worked until the two need to merge, and the only way through is a destructive
    # force-push. Use `bootstrap` unless you are certain nothing exists anywhere.
    mkdir -p "$DIR" || _die "could not create $DIR"
    ( cd "$DIR/.." 2>/dev/null || cd "$DIR"; env -u BEADS_DIR "$BD_BIN" init ) \
      || _die "bd init failed in $DIR"
    ;;

  bootstrap)
    DIR="${1:-$BATON_TRACKER_DIR}"
    [ -n "$DIR" ] || _die "bootstrap needs a directory"
    mkdir -p "$DIR" || _die "could not create $DIR"
    ( cd "$DIR/.." 2>/dev/null || cd "$DIR"; env -u BEADS_DIR "$BD_BIN" bootstrap ) \
      || _die "bd bootstrap failed in $DIR"
    ;;

  *) _unsup "$VERB" ;;
esac
