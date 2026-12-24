#!/usr/bin/env bash
# baton — tests for the tracker seam: scripts/tracker.sh, tracker/lib-registry.sh, tracker/beads.sh.
#
# Two things here decide real outcomes, so both are pinned rather than left to a careful reading:
#
#   NORMALIZATION.  Every skill now reads tasks through `get`. `bd show --json` returns a
#                   single-element ARRAY, and a bare `.status` against it makes jq exit 5 — which
#                   already happened once in baton:cleanup-worktrees, producing an empty status on
#                   every run and silently killing two of its buckets. `get` must always emit a
#                   bare object, and must never turn an unreadable status into a confident `open`.
#
#   THE FOLD.       baton:cleanup-worktrees decides whether to DELETE a worktree partly from the
#                   branch registry. The registry is an append-only log folded on read, so the
#                   fold is what a readiness signal actually comes from. A partial update that
#                   silently lands in a group of its own reads as "no readiness recorded" — which
#                   is safe, and also means the feature quietly does nothing.
#
# Hermetic: stubs `bd` with a tiny file-backed fake, so nothing touches a real tracker, the
# network, or the machine's beads install — and CI needs no `bd`. Only bash and jq are required.
# Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TRACKER="$HERE/tracker.sh"
LIB="$HERE/tracker/lib-registry.sh"
BEADS="$HERE/tracker/beads.sh"
for f in "$TRACKER" "$LIB" "$BEADS"; do [ -r "$f" ] || { echo "not found: $f" >&2; exit 2; }; done

command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }

TMP="$(mktemp -d)"
export BATON_STATE_WRITE_THROUGH=on XDG_STATE_HOME="$TMP/state"  # never the real state directory
export XDG_CACHE_HOME="$TMP/cache"                                 # nor the real bd version cache
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0

_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }

# =============================================================================================
# A stub `bd`. File-backed, just enough for the verbs under test, and deliberately reproducing
# the two bd shapes the backend exists to absorb: `show --json` returns an ARRAY, and `label
# list --json` returns a bare array of strings.
# =============================================================================================
STUBBIN="$TMP/bin"; mkdir -p "$STUBBIN"
STUBDB="$TMP/db"; mkdir -p "$STUBDB"
cat >"$STUBBIN/bd" <<'STUB'
#!/usr/bin/env bash
# Minimal fake bd. State lives under $STUB_DB, keyed by issue id.
set -uo pipefail
DB="${STUB_DB:?}"
# Record the BEADS_DIR each call saw, so a test can assert the seam pins it.
printf '%s\n' "${BEADS_DIR:-<unset>}" >>"$DB/.beads_dir_seen"
cmd="${1:-}"; shift || true
case "$cmd" in
  show)
    # bd emits an ARRAY, one element per id found (a single-element one for one id). Several ids
    # may be given; a missing one is skipped with a note on stderr, and when none is found bd
    # exits 1 with an error object on stdout. --include-comments adds each issue's comments.
    # Labels added since creation are folded in.
    ids=(); inc=""
    for a in "$@"; do case "$a" in --include-comments) inc=1 ;; -*) ;; *) ids+=("$a") ;; esac; done
    printf '%s\n' "${ids[*]:-}" >>"$DB/.shows"
    [ -f "$DB/.show_sleep" ] && sleep "$(cat "$DB/.show_sleep")"   # a slow store (read cache tests)
    found=""
    for id in ${ids[@]+"${ids[@]}"}; do
      [ -f "$DB/$id.json" ] || { echo "Issue $id not found" >&2; continue; }
      lab='null'; [ -s "$DB/$id.labels" ] && lab="$(jq -R . "$DB/$id.labels" | jq -s -c .)"
      com='null'; [ -n "$inc" ] && com="$(jq -s -c 'map(. + {author: "stub"})' "$DB/$id.comments" 2>/dev/null || echo '[]')"
      jq -c --argjson l "$lab" --argjson c "$com" \
        '(if $l == null then . else .labels = (((.labels // []) + $l) | unique) end) | if $c == null then . else .comments = $c end' "$DB/$id.json"
      found=1
    done >"$DB/.show.out"
    [ -n "$found" ] || { echo '{"error": "no issues found matching the provided IDs"}'; exit 1; }
    jq -s -c . "$DB/.show.out"
    ;;
  comments)
    id="${1:-}"
    if [ -f "$DB/$id.comments" ]; then jq -s -c '.' "$DB/$id.comments"; else echo '[]'; fi
    ;;
  comment)
    id="${1:-}"; shift
    [ -f "$DB/$id.json" ] || { echo "issue not found: $id" >&2; exit 1; }
    n=$(( $(wc -l <"$DB/$id.comments" 2>/dev/null || echo 0) + 1 ))
    # A stable, strictly increasing fake timestamp: real ordering is by created_at, and two
    # writes inside one wall-clock second must still fold newest-last.
    jq -cn --arg t "$1" --arg at "$(printf '2026-01-01T00:00:%02dZ' "$n")" \
      '{text:$t, created_at:$at}' >>"$DB/$id.comments"
    echo "✓ Comment added to $id"
    ;;
  label)
    sub="${1:-}"; id="${2:-}"
    case "$sub" in
      list) if [ -f "$DB/$id.labels" ]; then jq -R . "$DB/$id.labels" | jq -s -c .; else echo '[]'; fi ;;
      add)  echo "${3:-}" >>"$DB/$id.labels" ;;
      remove) if [ -f "$DB/$id.labels" ]; then grep -vxF -- "${3:-}" "$DB/$id.labels" >"$DB/$id.lt"; mv "$DB/$id.lt" "$DB/$id.labels"; fi ;;
      *) exit 1 ;;
    esac
    ;;
  dolt)
    # `bd dolt remote list`. $DB/.remote_out holds whatever bd would print.
    cat "$DB/.remote_out" 2>/dev/null
    ;;
  create)
    title="${1:-}"; shift || true
    desc=""; parent=""; labels=""; prio=2; xref=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --json) shift ;;
        --external-ref) xref="${2:-}"; shift 2 ;;
        -d)        desc="${2:-}";   shift 2 ;;
        --parent)  parent="${2:-}"; shift 2 ;;
        --labels)  labels="${2:-}"; shift 2 ;;
        -p)        prio="${2:-}";   shift 2 ;;
        *) shift ;;
      esac
    done
    n=$(( $(find "$DB" -maxdepth 1 -name '*.json' | wc -l) + 1 ))
    id="stub-$n"
    jq -n --arg id "$id" --arg t "$title" --arg d "$desc" --arg p "$parent" \
          --arg l "$labels" --argjson pr "$prio" --arg x "$xref" \
      '{id:$id, title:$t, description:$d, acceptance_criteria:"", notes:"", external_ref:$x,
        status:"open", priority:$pr, issue_type:"task",
        labels:(if $l == "" then [] else ($l|split(",")) end),
        parent:(if $p == "" then null else $p end),
        created_at:"2026-01-01T00:00:00Z", updated_at:"2026-01-01T00:00:00Z"}' >"$DB/$id.json"
    : >"$DB/$id.comments"
    jq -c '[.]' "$DB/$id.json"
    ;;
  update)
    id="${1:-}"; shift || true
    [ -f "$DB/$id.json" ] || { echo "issue not found: $id" >&2; exit 1; }
    while [ $# -gt 0 ]; do
      case "$1" in
        --status)   jq -c --arg v "${2:-}" '.status=$v'   "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        --priority) jq -c --arg v "${2:-}" '.priority=(($v|tonumber?) // $v)' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        --title)    jq -c --arg v "${2:-}" '.title=$v'       "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        --external-ref) jq -c --arg v "${2:-}" '.external_ref=$v' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        -d|--description)
                    jq -c --arg v "${2:-}" '.description=$v' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        --claim)    jq -c '.status="in_progress" | .assignee="stub"' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift ;;
        --set-metadata)   # key=value; bd keeps a JSON-object value as a STRING, so the backend must parse it
                    k="${2%%=*}"; v="${2#*=}"
                    jq -c --arg k "$k" --arg v "$v" '.metadata = ((.metadata // {}) + {($k): $v})' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        --unset-metadata)
                    jq -c --arg k "${2:-}" '.metadata = ((.metadata // {}) | del(.[$k]))' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"; shift 2 ;;
        *) shift ;;
      esac
    done
    ;;
  close)
    id="${1:-}"; shift || true
    [ -f "$DB/$id.json" ] || { echo "issue not found: $id" >&2; exit 1; }
    reason=""
    while [ $# -gt 0 ]; do case "$1" in --reason) reason="${2:-}"; shift 2 ;; *) shift ;; esac; done
    jq -c --arg r "$reason" '.status="closed" | .close_reason=$r' "$DB/$id.json" >"$DB/$id.t" \
      && mv "$DB/$id.t" "$DB/$id.json"
    ;;
  reopen)
    id="${1:-}"
    [ -f "$DB/$id.json" ] || { echo "issue not found: $id" >&2; exit 1; }
    jq -c '.status="open" | .close_reason=null' "$DB/$id.json" >"$DB/$id.t" && mv "$DB/$id.t" "$DB/$id.json"
    ;;
  note)
    id="${1:-}"
    [ -f "$DB/$id.json" ] || { echo "issue not found: $id" >&2; exit 1; }
    jq -c --arg n "${2:-}" '.notes = ((.notes // "") + $n)' "$DB/$id.json" >"$DB/$id.t" \
      && mv "$DB/$id.t" "$DB/$id.json"
    ;;
  link)
    # bd 1.1.0 vocabulary, and it is NOT the seam's: blocks|tracks|related|parent-child|
    # discovered-from. `relates-to` is rejected here exactly as real bd rejects it, which is what
    # makes the backend's translation testable at all.
    a="${1:-}"; b="${2:-}"; shift 2 || true
    type=blocks
    while [ $# -gt 0 ]; do case "$1" in --type) type="${2:-}"; shift 2 ;; *) shift ;; esac; done
    case "$type" in
      blocks|tracks|related|parent-child|discovered-from) ;;
      *) echo "Error: invalid dependency type \"$type\"" >&2; exit 1 ;;
    esac
    printf '%s %s %s\n' "$a" "$b" "$type" >>"$DB/.links"
    ;;
  list)
    status=""; label=""; limit=""; all=no
    while [ $# -gt 0 ]; do
      case "$1" in
        --json) shift ;;
        --all)  all=yes; shift ;;
        --status) status="${2:-}"; shift 2 ;;
        --label)  label="${2:-}";  shift 2 ;;
        --limit)  limit="${2:-}";  shift 2 ;;
        *) shift ;;
      esac
    done
    # Comma-separated, as bd takes it; every element must be a real bd status.
    for one in ${status//,/ }; do
      case "$one" in all|open|in_progress|blocked|deferred|closed|pinned|hooked) ;;
        *) echo "Error: invalid status \"$one\" (valid: open, in_progress, blocked, deferred, closed, pinned, hooked)" >&2; exit 1 ;;
      esac
    done
    jq -s -c --arg st "$status" --arg lb "$label" --arg all "$all" --arg lim "${limit:-0}" \
      '[ .[]
         # Some fixtures are deliberately not issue records (an `[]` for the not-found tests).
         # Real bd never lists a malformed row, so skip them rather than failing the whole read.
         | select(type == "object")
         | select($st == "" or $st == "all" or (.status as $s | $st | split(",") | index($s)))
         | select($lb == "" or ((.labels // []) | index($lb)))
         # Without --all (or an explicit status) bd shows only non-closed issues.
         | select($all == "yes" or $st != "" or .status != "closed") ]
       | (if ($lim|tonumber) > 0 then .[0:($lim|tonumber)] else . end)' \
      "$DB"/*.json 2>/dev/null || echo '[]'
    ;;
  ready)
    jq -s -c '[ .[] | select(type == "object") | select(.status == "open") ]' "$DB"/*.json 2>/dev/null || echo '[]'
    ;;
  children)
    id="${1:-}"
    jq -s -c --arg p "$id" '[ .[] | select(type == "object") | select(.parent == $p) ]' \
      "$DB"/*.json 2>/dev/null || echo '[]'
    ;;
  dep)
    # `bd dep list <id> [--direction=up] --json`
    id="${2:-}"
    if [ -f "$DB/$id.deps" ]; then cat "$DB/$id.deps"; else echo '[]'; fi
    ;;
  gc)
    # Folds the embedded journal like the real one, and says so the way bd 1.3.1 does. $DB/.gc_fail
    # makes it fail the way bd does (a warning, exit 0, no "complete" line); $DB/.gc_sleep slows it.
    printf '%s\n' "$*" >>"$DB/.gc_calls"
    [ -f "$DB/.gc_sleep" ] && sleep "$(cat "$DB/.gc_sleep")"
    [ -f "$DB/.gc_fail" ] && { echo "Warning: Dolt GC failed: disk on fire"; exit 0; }
    rm -f "${BEADS_DIR:?}"/embeddeddolt/*/.dolt/noms/vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv
    echo "Dolt GC: complete: 3.0 MB → 1.0 MB (freed 2.0 MB)"
    ;;
  *) echo "stub bd: unhandled '$cmd'" >&2; exit 1 ;;
esac
STUB
chmod +x "$STUBBIN/bd"

_mkissue() { # $1 = id, $2 = status  — writes a bd-shaped issue record
  jq -n --arg id "$1" --arg s "$2" \
    '{id:$id, title:"t", description:"d", acceptance_criteria:"a", notes:"n",
      status:$s, priority:2, issue_type:"task", labels:["baton"], parent:null,
      created_at:"2026-01-01T00:00:00Z", updated_at:"2026-01-02T00:00:00Z"}' \
    >"$STUBDB/$1.json"
  : >"$STUBDB/$1.comments"
}

_t() { # run the seam against the stub
  STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" \
    bash "$TRACKER" --type beads --tracker "$TMP/tracker-dir" "$@"
}

# =============================================================================================
echo "dispatch"

OUT="$(BATON_TRACKER_TEST=1 bash "$TRACKER" --type nosuchtracker capabilities 2>&1)"; RC=$?
_eq  "unknown backend type exits 1" "$RC" "1"
_has "unknown backend names the implemented ones" "$OUT" "implemented backends: beads"

OUT="$(bash "$TRACKER" --type '../../etc/passwd' capabilities 2>&1)"; RC=$?
_eq  "a type that could escape the backend dir is rejected" "$RC" "1"
_has "…and says why"                                       "$OUT" "invalid task_tracking.type"

# `capabilities` must answer with NO `bd` on PATH. baton:doctor calls it to learn which tools this
# backend needs, so requiring the tool in order to report the tool is a circle — on a machine
# without bd, doctor would get nothing back and could not say what was missing. Stripping PATH to
# a shell with no bd is how these cases catch it; CI (which has no bd) found the original.
_nobd() { PATH="$TMP/emptybin:/usr/bin:/bin" bash "$TRACKER" "$@"; }
mkdir -p "$TMP/emptybin"

OUT="$(_nobd --context - --tracker "$TMP/x" capabilities 2>/dev/null \
        <<<'{"task_tracking":{"type":"beads","dir":"/nope"}}' | jq -r .type)"
_eq "type comes from the context when --type is absent" "$OUT" "beads"

# An old context.yaml with no `type` at all must keep working — that is every context written
# before this seam existed.
OUT="$(_nobd --context - --tracker "$TMP/x" capabilities 2>/dev/null \
        <<<'{"task_tracking":{"dir":"/nope"}}' | jq -r .type)"
_eq "a context with no task_tracking.type defaults to beads" "$OUT" "beads"

_eq "capabilities answers with no bd installed — doctor asks it WHICH tools it needs" \
    "$(_nobd --type beads --tracker "$TMP/x" capabilities 2>/dev/null | jq -r '.tools | join(",")')" \
    "bd,jq"
OUT="$(_nobd --type beads --tracker "$TMP/x" get anything 2>&1)"; RC=$?
_eq  "…while a verb that really needs bd still fails loudly" "$RC" "1"
_has "…naming the missing tool"                             "$OUT" "bd is not installed"

OUT="$(_t nosuchverb 2>&1)"; RC=$?
_eq "an unimplemented verb exits 4, not 1" "$RC" "4"

# =============================================================================================
echo
echo "normalization — what every skill now reads"

_mkissue task-1 in_progress
rm -f "$STUBDB/.beads_dir_seen"

OUT="$(_t get task-1)"
_eq "get returns a bare OBJECT, not bd's single-element array" "$(printf '%s' "$OUT" | jq -r type)" "object"
_eq "…with the id"                                            "$(printf '%s' "$OUT" | jq -r .id)" "task-1"
_eq "…and a normalized status"                                "$(printf '%s' "$OUT" | jq -r .status)" "in_progress"
_eq "…and every contract field present"                       \
    "$(printf '%s' "$OUT" | jq -r '[.title,.description,.acceptance_criteria,.notes,.type] | join("|")')" \
    "t|d|a|n|task"

# The seam pins BEADS_DIR per call. An ambient one silently redirects every `bd` write with no
# error — the whole reason baton:beads Step 2 exists — so this must not depend on the caller.
_eq "the backend saw the tracker dir as BEADS_DIR" \
    "$(head -1 "$STUBDB/.beads_dir_seen")" "$TMP/tracker-dir"
OUT="$(BEADS_DIR=/somewhere/else _t get task-1 >/dev/null; tail -1 "$STUBDB/.beads_dir_seen")"
_eq "an ambient BEADS_DIR cannot leak past the seam" "$OUT" "$TMP/tracker-dir"

# An unrecognized status must never round down to `open`: cleanup-verdict.sh treats "the lookup
# failed" and "the task is open" completely differently.
_mkissue task-weird wibble
_eq "an unrecognized status becomes 'unknown', never 'open'" \
    "$(_t get task-weird | jq -r .status)" "unknown"

OUT="$(_t get task-missing 2>&1)"; RC=$?
_eq "a missing id exits 3 (NOT FOUND), not 1" "$RC" "3"

# bd exits 0 for some misses. An empty record would normalize into a task with an empty id and
# status `unknown` — a confident answer about nothing.
echo '[]' >"$STUBDB/task-empty.json"
RC=0; _t get task-empty >/dev/null 2>&1 || RC=$?
_eq "an empty result is NOT FOUND too, not an empty task" "$RC" "3"

_t label-add task-1 ready-for-worktree-delete
_eq "label-list returns a JSON array, never bd's bulleted prose" \
    "$(_t label-list task-1 | jq -c .)" '["ready-for-worktree-delete"]'

# =============================================================================================
echo
echo "the branch registry — round trip through the backend"

_mkissue task-reg open
_t record-branch task-reg --repo maestro --branch feat-a --worktree /wt/a --created 2026-02-01T00:00:00Z
_t record-branch task-reg --repo maestro --branch feat-b --worktree /wt/b --created 2026-02-02T00:00:00Z

_eq "one entry per branch" "$(_t list-branches task-reg | jq -r 'map(.branch) | join(",")')" "feat-a,feat-b"
_eq "…carrying the worktree path" "$(_t list-branches task-reg | jq -r '.[0].worktree')" "/wt/a"
_eq "…and starting at status open" "$(_t list-branches task-reg | jq -r '.[0].status')" "open"

# THE BUG THIS TEST EXISTS FOR: update-branch names only the branch. Before the fold learned to
# resolve a repo-less entry onto its group, this landed in a THIRD group and the folded view
# still showed status=open — the update looked like it took and did nothing.
_t update-branch task-reg feat-a status=pr-open pr=42
E="$(_t list-branches task-reg | jq -c '.[] | select(.branch=="feat-a")')"
_eq "a repo-less update folds onto the recorded branch, not into a group of its own" \
    "$(_t list-branches task-reg | jq -r length)" "2"
_eq "…and its status took"          "$(printf '%s' "$E" | jq -r .status)" "pr-open"
_eq "…and its pr number took"       "$(printf '%s' "$E" | jq -r .pr)" "42"
_eq "…while the worktree survived"  "$(printf '%s' "$E" | jq -r .worktree)" "/wt/a"
_eq "…and so did the creation time" "$(printf '%s' "$E" | jq -r .created)" "2026-02-01T00:00:00Z"
_eq "…and the other branch is untouched" \
    "$(_t list-branches task-reg | jq -r '.[] | select(.branch=="feat-b") | .status')" "open"

_t update-branch task-reg feat-a status=merged ready=yes
E="$(_t list-branches task-reg | jq -c '.[] | select(.branch=="feat-a")')"
_eq "a later update wins"                    "$(printf '%s' "$E" | jq -r .status)" "merged"
_eq "…without dropping an earlier field"     "$(printf '%s' "$E" | jq -r .pr)" "42"
_eq "…and the branch-scoped ready signal is recorded" "$(printf '%s' "$E" | jq -r .ready)" "yes"
_eq "…with the revision count as provenance" "$(printf '%s' "$E" | jq -r .revisions)" "3"

# A tracker people also talk in must not break the registry.
STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bd comment task-reg "looks good to me, merging" >/dev/null
STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bd comment task-reg '{"some":"other json"}' >/dev/null
_eq "human prose and unrelated JSON comments are skipped" \
    "$(_t list-branches task-reg | jq -r length)" "2"

OUT="$(_t update-branch task-reg feat-a stauts=merged 2>&1)"; RC=$?
_eq  "a typo'd field is rejected rather than silently stored" "$RC" "1"
_has "…and the message lists the real fields"                "$OUT" "unknown branch field 'stauts'"

OUT="$(_t update-branch task-reg feat-a status=bananas 2>&1)"; RC=$?
_eq  "an out-of-vocabulary status is rejected" "$RC" "1"
_has "…and lists the vocabulary"               "$OUT" "no-change"

# A review entry: kind, the PR it reviews, and our review outcome when the reviewer closed it.
_mkissue task-rev open
_t record-branch task-rev --repo maestro --branch review/12-feat --worktree /wt/r --created 2026-02-03T00:00:00Z
_t update-branch task-rev review/12-feat kind=review pr=12 pr_url=https://github.com/o/maestro/pull/12
_t update-branch task-rev review/12-feat status=reviewed ready=yes review_state=CHANGES_REQUESTED
E="$(_t list-branches task-rev | jq -c '.[0]')"
_eq "a review entry folds kind, pr, pr_url and review_state" \
    "$(jq -r '[.kind, .pr, .pr_url, .status, .ready, .review_state] | join(" ")' <<<"$E")" \
    "review 12 https://github.com/o/maestro/pull/12 reviewed yes CHANGES_REQUESTED"

_mkissue task-nobr open
_eq "a task with no branches yields an empty array, not an error" \
    "$(_t list-branches task-nobr | jq -c .)" "[]"

# =============================================================================================
echo
echo "get-many — many tasks, with decisions and branches, in one bd call (jbh-3pif)"

_mkissue task-gm open
_t record-branch task-gm --repo maestro --branch gm-a --worktree /wt/gm --created 2026-02-03T00:00:00Z >/dev/null
DID="$(_t decide task-gm --question "Which?" --option one --option two | tail -1 | tr -d '[:space:]')"
: >"$STUBDB/.shows"
GM="$(_t get-many task-gm missing-1 task-reg task-gm --with decisions,branches)"; RC=$?
_eq "exit 0 with an unknown id among them"  "$RC" 0
_eq "one bd show for all of them"           "$(cat "$STUBDB/.shows")" "task-gm missing-1 task-reg task-gm"
_eq "request order, each once, unknown left out" "$(jq -c 'map(.id)' <<<"$GM")" '["task-gm","task-reg"]'
_eq "task is exactly what get returns"      "$(jq -c '.[0].task' <<<"$GM")" "$(_t get task-gm | jq -c .)"
_eq "decisions are exactly decisions --all" "$(jq -c '.[0].decisions' <<<"$GM")" "$(_t decisions task-gm --all)"
_eq "…and carry the one just posed"         "$(jq -r '.[0].decisions[0].id' <<<"$GM")" "$DID"
_eq "branches are exactly list-branches"    "$(jq -c '.[1].branches' <<<"$GM")" "$(_t list-branches task-reg)"
_eq "without --with: tasks only, no comments read" \
    "$(_t get-many task-gm | jq -c '.[0] | keys')" '["id","task"]'
_eq "--with branches alone"                 "$(_t get-many task-gm --with branches | jq -c '.[0] | keys')" '["branches","id","task"]'
_eq "none of them known: an empty array"    "$(_t get-many missing-1 missing-2)" "[]"
_eq "no ids: an empty array"                "$(_t get-many)" "[]"
_eq "an unknown --with part: exit 1"        "$(_t get-many task-gm --with nope >/dev/null 2>&1; echo $?)" 1
_eq "capabilities lists it"                 "$(_t capabilities | jq -r '.verbs | index("get-many") != null')" true

# A backend without get-many (exit 4) gets it composed by tracker.sh from get, decisions --all and
# list-branches: the same answer, so no caller needs a fallback of its own.
CP="$TMP/compose"; mkdir -p "$CP/tracker"
cp "$TRACKER" "$CP/"; cp "$HERE"/tracker/lib-*.sh "$CP/tracker/"
cat >"$CP/tracker/plain.sh" <<'EOF2'
#!/usr/bin/env bash
D="$BATON_TRACKER_DIR"; echo "$*" >>"$D/calls"
case "$1" in
  get) [ -f "$D/$2.json" ] || exit 3; cat "$D/$2.json" ;;
  decisions) [ "$2" = nodec ] && exit 4; echo "[{\"id\":\"d-$2\"}]" ;;
  list-branches) [ "$2" = broken ] && exit 1; echo "[{\"branch\":\"b-$2\"}]" ;;
  *) exit 4 ;;
esac
EOF2
PD="$TMP/plain"; mkdir -p "$PD"
for i in p-1 p-2 nodec broken; do echo "{\"id\":\"$i\",\"title\":\"$i\"}" >"$PD/$i.json"; done
_pl() { BATON_STATE_WRITE_THROUGH=off bash "$CP/tracker.sh" --type plain --tracker "$PD" "$@"; }
_eq "composed: the same shape" \
    "$(_pl get-many p-1 gone p-2 p-1 --with decisions,branches)" \
    '[{"id":"p-1","task":{"id":"p-1","title":"p-1"},"decisions":[{"id":"d-p-1"}],"branches":[{"branch":"b-p-1"}]},{"id":"p-2","task":{"id":"p-2","title":"p-2"},"decisions":[{"id":"d-p-2"}],"branches":[{"branch":"b-p-2"}]}]'
_eq "composed: a part the backend lacks is left out" \
    "$(_pl get-many nodec --with decisions,branches | jq -c '.[0] | keys')" '["branches","id","task"]'
_eq "composed: a failed part fails the call" \
    "$(_pl get-many broken --with branches >/dev/null 2>&1; echo $?)" 1
_eq "composed: without --with, gets only" \
    "$(: >"$PD/calls"; _pl get-many p-1 p-2 >/dev/null; cat "$PD/calls" | tr '\n' ';')" "get-many p-1 p-2;get p-1;get p-2;"

# =============================================================================================
echo
echo "renaming a branch — rename-branch, and update-branch refusing branch="

_mkissue task-ren open
_t record-branch task-ren --repo maestro --branch old-name --worktree /wt/ren --created 2026-05-01T00:00:00Z
_t update-branch task-ren old-name status=open note=started

# THE BUG THIS EXISTS FOR: `branch` is the group key, yet update-branch accepted branch= as a
# field. It appended a partial entry under the NEW name — a second group — and the real entry
# stayed under the old name, so the registry showed the old one and the call looked like it took.
OUT="$(_t update-branch task-ren old-name branch=new-name 2>&1)"; RC=$?
_eq  "update-branch refuses branch= instead of silently forking a group" "$RC" "1"
_has "…and points at rename-branch"                                     "$OUT" "rename-branch task-ren old-name new-name"
_eq  "…and appends nothing"   "$(_t list-branches task-ren | jq -r 'map(.branch) | join(",")')" "old-name"

_t rename-branch task-ren old-name new-name
E="$(_t list-branches task-ren | jq -c '.[0]')"
_eq "a renamed branch stays ONE entry"           "$(_t list-branches task-ren | jq -r length)" "1"
_eq "…under its new name"                        "$(jq -r .branch <<<"$E")" "new-name"
_eq "…keeping its worktree and creation time"    "$(jq -r '"\(.worktree) \(.created)"' <<<"$E")" "/wt/ren 2026-05-01T00:00:00Z"
_eq "…and the fields set before the rename"      "$(jq -r .note <<<"$E")" "started"
_eq "…with the old name kept as history"         "$(jq -c .previous_branches <<<"$E")" '["old-name"]'
_eq "…and the rename counted as a revision"      "$(jq -r .revisions <<<"$E")" "3"
_eq "…and the repo carried onto the event"       "$(jq -r .repo <<<"$E")" "maestro"

_t update-branch task-ren new-name status=merged ready=yes
_eq "updates by the new name land on the renamed entry" \
    "$(_t list-branches task-ren | jq -r '.[0] | "\(.status) \(.ready) \(.worktree)"')" "merged yes /wt/ren"

_t rename-branch task-ren new-name third-name
_eq "a second rename chains, oldest name first" \
    "$(_t list-branches task-ren | jq -c '.[0].previous_branches')" '["old-name","new-name"]'
_eq "…and still folds to one entry with everything on it" \
    "$(_t list-branches task-ren | jq -r '.[] | "\(.branch) \(.status) \(.worktree)"')" "third-name merged /wt/ren"

OUT="$(_t rename-branch task-ren no-such other 2>&1)"; RC=$?
_eq  "renaming a branch the registry has never seen is refused" "$RC" "1"
_has "…naming it"                                               "$OUT" "no branch entry 'no-such'"

_t record-branch task-ren --repo maestro --branch taken --worktree /wt/t --created 2026-05-02T00:00:00Z
N="$(_t list-branches task-ren | jq -r length)"
OUT="$(_t rename-branch task-ren third-name taken 2>&1)"; RC=$?
_eq  "renaming onto a name that already has an entry is refused" "$RC" "1"
_has "…because two histories would merge"                        "$OUT" "merge two histories"
_eq  "…and nothing is written"  "$(_t list-branches task-ren | jq -r length)" "$N"

_eq "renaming to the same name is refused" \
    "$(_t rename-branch task-ren taken taken >/dev/null 2>&1; echo $?)" "1"
_eq "rename-branch needs both names" \
    "$(_t rename-branch task-ren taken >/dev/null 2>&1; echo $?)" "1"
_eq "rename-branch is advertised in capabilities" \
    "$(_t capabilities | jq -r '.verbs | index("rename-branch") != null')" "true"

# =============================================================================================
# `remote` is what baton:session-start consults BEFORE pulling, so a false "configured" is the
# wrong direction to fail in — it would green-light a sync against a tracker with no remote, or
# against whatever a rewritten config now points at.
echo
echo "remote — the pre-sync safety check"

printf 'No remotes configured.\n' >"$STUBDB/.remote_out"
_eq "no remote configured reports configured=false" \
    "$(_t remote | jq -r .configured)" "false"
# The specific trap: the prose's second whitespace field is "remotes", so a bare `$2` reported a
# configured remote by that name. Observed against bd 1.1.0.
_eq "…and does not name a remote called 'remotes'" \
    "$(_t remote | jq -r .remote)" ""

printf 'origin               git+ssh://git@github.com/o/r.git\n' >"$STUBDB/.remote_out"
_eq "a real remote is reported"        "$(_t remote | jq -r .configured)" "true"
_eq "…as the URL, not the column name" "$(_t remote | jq -r .remote)" "git+ssh://git@github.com/o/r.git"

printf 'origin  git@github.com:o/r.git\n' >"$STUBDB/.remote_out"
_eq "an scp-style remote is recognized too" "$(_t remote | jq -r .remote)" "git@github.com:o/r.git"

: >"$STUBDB/.remote_out"
_eq "empty output reports configured=false" "$(_t remote | jq -r .configured)" "false"

# =============================================================================================
echo
echo "the fold, directly — pure, no backend"

# Sourced so the fold can be exercised with hand-written comment streams: the shapes below are
# awkward to produce through a backend and are exactly where a wrong answer would be quiet.
BATON_TRACKER_TYPE=test
_reg_comments_json() { :; }
_reg_comment_add() { :; }
# shellcheck source=./tracker/lib-registry.sh
. "$LIB"

_fold() { printf '%s' "$1" | _reg_fold; }

# A bead with three branches over its life — the provenance case this feature was filed for.
THREE='[
 {"text":"{\"baton\":\"branch\",\"v\":1,\"repo\":\"h\",\"branch\":\"b1\",\"created\":\"2026-01-01T00:00:00Z\",\"status\":\"merged\"}","created_at":"2026-01-01T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"v\":1,\"repo\":\"h\",\"branch\":\"b2\",\"created\":\"2026-01-02T00:00:00Z\",\"status\":\"merged\"}","created_at":"2026-01-02T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"v\":1,\"repo\":\"h\",\"branch\":\"b3\",\"created\":\"2026-01-03T00:00:00Z\",\"status\":\"open\"}","created_at":"2026-01-03T00:00:00Z"}]'
_eq "three branches on one task stay three entries" "$(_fold "$THREE" | jq -r 'map(.branch)|join(",")')" "b1,b2,b3"
_eq "…ordered oldest first"                          "$(_fold "$THREE" | jq -r '.[0].branch')" "b1"

# Out-of-order arrival. A backend that hands back a differently ordered stream must not invert
# which entry wins — that would silently un-merge a merged branch.
OOO='[
 {"text":"{\"baton\":\"branch\",\"branch\":\"b\",\"repo\":\"r\",\"status\":\"merged\"}","created_at":"2026-01-09T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"branch\":\"b\",\"repo\":\"r\",\"status\":\"open\",\"worktree\":\"/w\"}","created_at":"2026-01-01T00:00:00Z"}]'
_eq "the newest entry wins regardless of arrival order" "$(_fold "$OOO" | jq -r '.[0].status')" "merged"
_eq "…and the older entry's other fields survive"       "$(_fold "$OOO" | jq -r '.[0].worktree')" "/w"

# The same branch name in two repos: a repo-less update is documented to apply to both, and must
# never quietly pick one.
TWOREPO='[
 {"text":"{\"baton\":\"branch\",\"repo\":\"r1\",\"branch\":\"main-fix\",\"status\":\"open\"}","created_at":"2026-01-01T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"repo\":\"r2\",\"branch\":\"main-fix\",\"status\":\"open\"}","created_at":"2026-01-02T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"branch\":\"main-fix\",\"status\":\"merged\"}","created_at":"2026-01-03T00:00:00Z"}]'
_eq "one branch name in two repos stays two entries" "$(_fold "$TWOREPO" | jq -r length)" "2"
_eq "…and a repo-less update reaches both"           "$(_fold "$TWOREPO" | jq -r 'map(.status)|unique|join(",")')" "merged"

_eq "a stream with no registry entries folds to []" \
    "$(_fold '[{"text":"just talking","created_at":"2026-01-01T00:00:00Z"}]' | jq -c .)" "[]"
_eq "an entry with no branch is dropped — it names nothing to act on" \
    "$(_fold '[{"text":"{\"baton\":\"branch\",\"repo\":\"r\"}","created_at":"2026-01-01T00:00:00Z"}]' | jq -c .)" "[]"
_eq "an empty stream folds to []" "$(_fold '[]' | jq -c .)" "[]"

# Renames, folded directly: the shapes a backend would rarely produce in one test.
REN='[
 {"text":"{\"baton\":\"branch\",\"repo\":\"r\",\"branch\":\"a\",\"worktree\":\"/w\",\"created\":\"2026-01-01T00:00:00Z\",\"status\":\"open\",\"new\":true}","created_at":"2026-01-01T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"repo\":\"r\",\"branch\":\"b\",\"renamed_from\":\"a\"}","created_at":"2026-01-02T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"repo\":\"r\",\"branch\":\"a\",\"worktree\":\"/w2\",\"created\":\"2026-01-03T00:00:00Z\",\"status\":\"open\",\"new\":true}","created_at":"2026-01-03T00:00:00Z"}]'
_eq "a name recorded again AFTER a rename is a new branch, not pulled into the renamed one" \
    "$(_fold "$REN" | jq -r 'map("\(.branch):\(.worktree)") | join(",")')" "b:/w,a:/w2"
_eq "…and only the renamed one carries previous_branches" \
    "$(_fold "$REN" | jq -c 'map(.previous_branches // null)')" '[["a"],null]'

REN2='[
 {"text":"{\"baton\":\"branch\",\"repo\":\"r1\",\"branch\":\"x\",\"status\":\"open\"}","created_at":"2026-01-01T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"repo\":\"r2\",\"branch\":\"x\",\"status\":\"open\"}","created_at":"2026-01-01T00:00:01Z"},
 {"text":"{\"baton\":\"branch\",\"repo\":\"r1\",\"branch\":\"y\",\"renamed_from\":\"x\"}","created_at":"2026-01-02T00:00:00Z"}]'
_eq "a rename names its repo: the same name in another repo keeps it" \
    "$(_fold "$REN2" | jq -r 'map("\(.repo)/\(.branch)") | sort | join(",")')" "r1/y,r2/x"

_eq "an entry that was never renamed has no previous_branches key" \
    "$(_fold "$THREE" | jq -r 'map(has("previous_branches")) | any')" "false"

# =============================================================================================
echo
echo "option parsing — a value-taking flag given no value"

# These MUST terminate. `while [ $# -gt 0 ]` with `shift 2` and no `set -e` spins forever when the
# flag is the last argument: bash's `shift 2` on one positional fails and shifts NOTHING, so the
# loop never advances. Every one of these hung before the guard went in, and they are invoked
# from LLM-written snippets where an unset variable trivially produces the shape
# (`list --limit $LIMIT`). Bounded with an alarm so a regression fails the suite instead of
# hanging CI until it is killed.
if command -v perl >/dev/null 2>&1; then
  _timed() { perl -e 'alarm shift; exec @ARGV' 5 "$@" >/dev/null 2>&1; }
else
  _timed() { "$@" >/dev/null 2>&1; }   # no perl: still asserts the exit code, just unbounded
fi
_rc() { _timed "$@"; echo $?; }

_eq "tracker.sh --context with no value is a usage error, not a hang" \
    "$(_rc bash "$TRACKER" --context)" "1"
_eq "tracker.sh --tracker with no value is a usage error, not a hang" \
    "$(_rc bash "$TRACKER" --tracker)" "1"
_eq "tracker.sh --type with no value is a usage error, not a hang" \
    "$(_rc bash "$TRACKER" --type)" "1"
_eq "a backend verb flag with no value is a usage error, not a hang" \
    "$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" _rc bash "$TRACKER" --type beads --tracker "$TMP/d" list --limit)" "1"
_eq "update --description-file with no value is a usage error, not a hang" \
    "$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" _rc bash "$TRACKER" --type beads --tracker "$TMP/d" update task-1 --description-file)" "1"
_has "…and it names the offending option" \
    "$(bash "$TRACKER" --context 2>&1)" "needs a value"

# =============================================================================================
echo
echo "a resolved context is required before any bd call"

# An EMPTY tracker directory is not "use the default": bd falls back to discovering a .beads/
# under $PWD, so a failed context resolve silently redirects reads AND writes to whatever tracker
# happens to be beneath the caller. The check has to be up front — inside _bd() it is swallowed
# by `get`'s `$(...) || exit 3` and re-reported as NOT FOUND, a confident answer about a tracker
# that was never opened.
OUT="$(printf '%s' '{"task_tracking":{"type":"beads"}}' \
  | STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bash "$TRACKER" --context - get anything 2>&1)"; RC=$?
_eq  "a context with no task_tracking.dir exits 1, not 3 (which would mean 'no such task')" "$RC" "1"
_has "…and says the tracker directory is the problem" "$OUT" "no tracker directory"

OUT="$(bash "$TRACKER" --context "$TMP/definitely-not-here.json" get x 2>&1)"; RC=$?
_eq  "an unreadable --context is a usage error" "$RC" "1"
_has "…naming the file" "$OUT" "not readable"

OUT="$(printf 'not json' | bash "$TRACKER" --context - get x 2>&1)"; RC=$?
_eq  "a non-JSON --context is a usage error" "$RC" "1"
_has "…saying so" "$OUT" "not valid JSON"

_eq "capabilities still answers with no tracker directory at all" \
    "$(printf '%s' '{"task_tracking":{"type":"beads"}}' | bash "$TRACKER" --context - capabilities | jq -r .type)" \
    "beads"

# =============================================================================================
echo
echo "status normalization covers bd's whole vocabulary"

# bd 1.1.0: open, in_progress, blocked, deferred, closed, pinned, hooked. The seam has no name
# for the last three, and `unknown` is NOT a safe place to put them — downstream it means the
# LOOKUP FAILED (cleanup-verdict.sh prints "[bead lookup FAILED — state unknown]"), so a
# deferred bead would be reported as a broken tracker on every cleanup and status run. They map
# to `open`: non-terminal, honest, and fail-safe, since an open task blocks a worktree removal.
for st in open in_progress blocked closed; do
  _mkissue "st-$st" "$st"
  _eq "status '$st' passes through" "$(_t get "st-$st" | jq -r .status)" "$st"
done
for st in deferred pinned hooked; do
  _mkissue "st-$st" "$st"
  _eq "status '$st' maps to open, never unknown" "$(_t get "st-$st" | jq -r .status)" "open"
done
_mkissue st-bogus wat
_eq "a status the seam has never heard of is still unknown" "$(_t get st-bogus | jq -r .status)" "unknown"

# =============================================================================================
echo
echo "edge types are translated to bd's vocabulary, not passed through"

# The seam says `relates-to`; bd says `related`. Passing the seam's spelling straight through was
# rejected by bd on every call, so a documented, validated verb could never once have succeeded.
_mkissue link-a open; _mkissue link-b open
_eq "link --type relates-to succeeds"       "$(_t link link-a link-b --type relates-to >/dev/null 2>&1; echo $?)" "0"
_eq "…and reaches bd as its own spelling"   "$(tail -1 "$STUBDB/.links" | awk '{print $3}')" "related"
_eq "link --type blocks is unchanged"       "$(_t link link-a link-b --type blocks >/dev/null 2>&1; tail -1 "$STUBDB/.links" | awk '{print $3}')" "blocks"
_eq "a type outside the seam vocabulary is refused" \
    "$(_t link link-a link-b --type tracks >/dev/null 2>&1; echo $?)" "1"

# The read side maps back, and anything bd grows that the seam has no name for reads as
# relates-to rather than leaking a backend-specific string to callers that filter on type.
cat >"$STUBDB/dep-src.deps" <<'DEPS'
[{"id":"d1","title":"t1","status":"open","dependency_type":"related"},
 {"id":"d2","title":"t2","status":"deferred","dependency_type":"tracks"},
 {"id":"d3","title":"t3","status":"closed","dependency_type":"blocks"}]
DEPS
_mkissue dep-src open
_eq "bd's 'related' reads back as the seam's 'relates-to'" \
    "$(_t deps dep-src | jq -r '.[0].type')" "relates-to"
_eq "an edge type the seam has no name for reads as relates-to" \
    "$(_t deps dep-src | jq -r '.[1].type')" "relates-to"
_eq "…and blocks survives, since callers filter on it" \
    "$(_t deps dep-src | jq -r '.[2].type')" "blocks"
_eq "edge status is normalized by the same rules as a task" \
    "$(_t deps dep-src | jq -r '.[1].status')" "open"

# =============================================================================================
echo
echo "write verbs"

NEW="$(_t create "a new task" --description "the WRONG body" --labels "baton,architecture" --priority 1)"
_eq "create prints ONLY an id — callers capture it straight into \$LEAF" \
    "$(printf '%s' "$NEW" | wc -l | tr -d ' ')" "0"
_has "…and it looks like an id" "$NEW" "stub-"
_eq "…with the labels it was given" "$(_t get "$NEW" | jq -r '.labels|join(",")')" "baton,architecture"

_t update "$NEW" --status in_progress
_eq "update --status takes"        "$(_t get "$NEW" | jq -r .status)" "in_progress"
_t claim "$NEW"
_eq "claim sets in_progress"       "$(_t get "$NEW" | jq -r .status)" "in_progress"
_t close "$NEW" --reason "done in a test"
_eq "close takes"                  "$(_t get "$NEW" | jq -r .status)" "closed"
_eq "…and keeps the reason"        "$(_t get "$NEW" | jq -r .close_reason)" "done in a test"
_t reopen "$NEW"
_eq "reopen takes"                 "$(_t get "$NEW" | jq -r .status)" "open"
_eq "close with no --reason is refused" "$(_t close "$NEW" >/dev/null 2>&1; echo $?)" "1"
_eq "update with nothing to change is refused" "$(_t update "$NEW" >/dev/null 2>&1; echo $?)" "1"

# REVISING TEXT. The case that forced this in: a task captured with a wrong acceptance criterion
# in its body. `note` appends, so the wrong text would have stayed above the correction; the
# only fix was a replacement task and a superseded tombstone. `update --title/--description`
# REPLACES — that is the whole point — so assert the old text is gone, not just the new present.
_t update "$NEW" --title "a corrected title"
_eq "update --title replaces the title" "$(_t get "$NEW" | jq -r .title)" "a corrected title"
_t update "$NEW" --description "the corrected body"
_eq "update --description replaces the body"        "$(_t get "$NEW" | jq -r .description)" "the corrected body"
_eq "…and the old text is gone, not appended to"    "$(_t get "$NEW" | jq -r '.description | contains("WRONG")')" "false"
printf 'line one\nline two\n' >"$TMP/body.txt"
_t update "$NEW" --description-file "$TMP/body.txt"
_eq "update --description-file reads the body from a file" \
    "$(_t get "$NEW" | jq -r .description)" "$(printf 'line one\nline two')"
printf 'from stdin\n' | _t update "$NEW" --description-file -
_eq "update --description-file - reads the body from stdin" "$(_t get "$NEW" | jq -r .description)" "from stdin"
_t update "$NEW" --title "both at once" --description "both at once body" --priority 3
_eq "text and non-text fields update in one call" \
    "$(_t get "$NEW" | jq -r '[.title, .description, (.priority|tostring)] | join("|")')" \
    "both at once|both at once body|3"
# An empty replacement is a blanked task, not a correction; refuse it before bd sees it, and
# refuse an unreadable file the same way, so a typo'd path cannot become an empty body either.
_eq "update --description '' is refused (never blank a body)" \
    "$(_t update "$NEW" --description "" >/dev/null 2>&1; echo $?)" "1"
_eq "update --description-file with an empty file is refused" \
    "$(: >"$TMP/empty.txt"; _t update "$NEW" --description-file "$TMP/empty.txt" >/dev/null 2>&1; echo $?)" "1"
_eq "update --description-file with a missing file is refused" \
    "$(_t update "$NEW" --description-file "$TMP/nope.txt" >/dev/null 2>&1; echo $?)" "1"
_eq "update --title '' is refused" "$(_t update "$NEW" --title "" >/dev/null 2>&1; echo $?)" "1"
_eq "--description and --description-file together is a usage error" \
    "$(_t update "$NEW" --description x --description-file "$TMP/body.txt" >/dev/null 2>&1; echo $?)" "1"
_eq "…and none of the refusals touched the task" \
    "$(_t get "$NEW" | jq -r '[.title, .description] | join("|")')" "both at once|both at once body"
_eq "capabilities names the fields update can change — a caller checks it before relying on one" \
    "$(_t capabilities | jq -r '.update_fields | join(",")')" "status,priority,title,description,external_ref"

# EXTERNAL REF: the task's id in an outside tracker that is the official record (jbh-py07). An
# empty value from bd is "none", so `get` never shows "" where a caller tests for null.
_eq "a task created without --external-ref has external_ref null" "$(_t get "$NEW" | jq -c .external_ref)" "null"
XR="$(_t create "tracks a remote ticket" --external-ref "jira-ABC-110")"
_eq "create --external-ref is stored and read back" "$(_t get "$XR" | jq -r .external_ref)" "jira-ABC-110"
_t update "$XR" --external-ref "jira-ABC-111"
_eq "update --external-ref replaces it" "$(_t get "$XR" | jq -r .external_ref)" "jira-ABC-111"
_t update "$XR" --external-ref ""
_eq "update --external-ref '' clears it to null" "$(_t get "$XR" | jq -c .external_ref)" "null"
_eq "list carries external_ref too" "$(_t update "$XR" --external-ref "jira-ABC-112"; _t list | jq -r --arg id "$XR" '.[] | select(.id == $id) | .external_ref')" "jira-ABC-112"

# `--label` needs `--all` in bd to reach past the default status filter. baton:whereami counts
# ready-for-worktree-delete across CLOSED beads, which is most of them — without --all it reports
# zero and the cleanup summary silently under-counts.
_mkissue lbl-closed closed
jq -c '.labels=["ready-for-worktree-delete"]' "$STUBDB/lbl-closed.json" >"$STUBDB/lbl-closed.tmp" \
  && mv "$STUBDB/lbl-closed.tmp" "$STUBDB/lbl-closed.json"
_eq "list --label reaches closed tasks (bd needs --all for that)" \
    "$(_t list --label ready-for-worktree-delete | jq -r 'map(.id)|join(",")')" "lbl-closed"
# `all` on an empty array is true, so assert both halves — otherwise a list that returns nothing
# passes this vacuously, which is exactly how a broken filter would look.
_eq "list --status closed returns something"  "$(_t list --status closed | jq -r 'length > 0')" "true"
_eq "…and all of it is closed"                "$(_t list --status closed | jq -r 'all(.status == "closed")')" "true"
_eq "list --limit truncates"              "$(_t list --status open --limit 2 | jq -r length)" "2"
_eq "ready returns open tasks as an array" "$(_t ready | jq -r 'type')" "array"
_eq "a verb this backend lacks exits 4, not 1" "$(_t show x >/dev/null 2>&1; echo $?)" "4"

# =============================================================================================
echo
echo "the registry does not carry a finished worktree's readiness onto a new one"

# The failure this guards: one still-open leaf, two worktrees over its life. The slug is derived
# from the bead's own title, so the second worktree plausibly regenerates the SAME branch name
# (and a naming.branch template with no slug component makes it certain). Folding the new entry
# onto the old group inherited ready=yes and keep_task_open=yes — together, exactly the signal
# baton:cleanup-worktrees auto-removes a worktree on, with no prompt, while the reason line
# claimed the readiness was recorded against THIS branch.
_mkissue task-epoch open
_t record-branch task-epoch --repo maestro --branch reused --worktree /wt/A --created 2026-03-01T00:00:00Z
_t update-branch task-epoch reused status=merged ready=yes keep_task_open=yes pr=99
E="$(_t list-branches task-epoch | jq -c '.[0]')"
_eq "the first worktree folds to ready"       "$(printf '%s' "$E" | jq -r .ready)" "yes"

_t record-branch task-epoch --repo maestro --branch reused --worktree /wt/B --created 2026-03-09T00:00:00Z
E="$(_t list-branches task-epoch | jq -c '.[0]')"
_eq "re-recording the branch keeps ONE entry"        "$(_t list-branches task-epoch | jq -r length)" "1"
_eq "…pointing at the new worktree"                  "$(printf '%s' "$E" | jq -r .worktree)" "/wt/B"
_eq "…with ready NOT inherited"                      "$(printf '%s' "$E" | jq -r '.ready // "absent"')" "absent"
_eq "…nor keep_task_open"                            "$(printf '%s' "$E" | jq -r '.keep_task_open // "absent"')" "absent"
_eq "…nor the old PR number"                         "$(printf '%s' "$E" | jq -r '.pr // "absent"')" "absent"
_eq "…back to an open status"                        "$(printf '%s' "$E" | jq -r .status)" "open"
_eq "…and the creation time is the NEW worktree's"   "$(printf '%s' "$E" | jq -r .created)" "2026-03-09T00:00:00Z"
_eq "…with revisions counted from the new epoch"     "$(printf '%s' "$E" | jq -r .revisions)" "1"

_t update-branch task-epoch reused status=merged ready=yes
_eq "a partial update after the reset still overlays" \
    "$(_t list-branches task-epoch | jq -r '.[0].ready')" "yes"
_eq "…without disturbing the worktree path" \
    "$(_t list-branches task-epoch | jq -r '.[0].worktree')" "/wt/B"

# Entries written before the epoch marker existed must keep their old meaning rather than
# silently collapsing to a single revision.
LEGACY='[
 {"text":"{\"baton\":\"branch\",\"v\":1,\"repo\":\"m\",\"branch\":\"b\",\"worktree\":\"/wt/A\",\"created\":\"2026-01-01T00:00:00Z\",\"status\":\"open\"}","created_at":"2026-01-01T00:00:00Z"},
 {"text":"{\"baton\":\"branch\",\"v\":1,\"branch\":\"b\",\"status\":\"merged\",\"ready\":\"yes\"}","created_at":"2026-01-02T00:00:00Z"}]'
_eq "a stream with no epoch marker folds whole, as before" "$(_fold "$LEGACY" | jq -r '.[0].ready')" "yes"
_eq "…keeping its full revision count"                     "$(_fold "$LEGACY" | jq -r '.[0].revisions')" "2"

# =============================================================================================
echo
echo "a parked branch records what it is waiting on"

# baton:finish writes these beside keep_task_open when it leaves a task open on purpose.
_mkissue task-park open
_t record-branch task-park --repo maestro --branch parked --worktree /wt/P --created 2026-04-01T00:00:00Z
_t update-branch task-park parked status=merged ready=yes keep_task_open=yes \
   "waiting_on=a 7-day check of the nightly backup" until=2026-04-08
E="$(_t list-branches task-park | jq -c '.[0]')"
_eq "waiting_on folds in, spaces and all" "$(jq -r .waiting_on <<<"$E")" "a 7-day check of the nightly backup"
_eq "…and until beside it"                "$(jq -r .until <<<"$E")" "2026-04-08"
_eq "until must be an ISO date"           "$(_t update-branch task-park parked until=next-week >/dev/null 2>&1; echo $?)" "1"
_eq "…and a refused write appends nothing" "$(_t list-branches task-park | jq -r '.[0].until')" "2026-04-08"
_t update-branch task-park parked until=
_eq "an empty until clears it"            "$(_t list-branches task-park | jq -r '.[0].until')" ""
_t record-branch task-park --repo maestro --branch parked --worktree /wt/Q
_eq "a new epoch does not inherit the reason" \
    "$(_t list-branches task-park | jq -r '.[0].waiting_on // "absent"')" "absent"

# =============================================================================================
echo
echo "whoami names the actor claim assigns to"

_eq "BEADS_ACTOR wins, as it does for bd" \
    "$(BEADS_ACTOR="Pat Doe" _t whoami | jq -r '"\(.user)|\(.source)"')" "Pat Doe|BEADS_ACTOR"
mkdir -p "$TMP/who/.beads"; git -C "$TMP/who" init -q; git -C "$TMP/who" config user.name "Repo User"
_eq "…else git user.name, read in the tracker's own repo" \
    "$(env -u BEADS_ACTOR STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bash "$TRACKER" --type beads --tracker "$TMP/who/.beads" whoami | jq -r '"\(.user)|\(.source)"')" \
    "Repo User|git user.name"
_eq "…and is advertised in capabilities" \
    "$(_t capabilities | jq -r '.verbs | index("whoami") != null')" "true"


# =============================================================================================
echo
echo "declared state: the state verb, its vocabulary and its bookkeeping"

_mkissue st-1 open
_eq "a task with no state reads state null" "$(_t get st-1 | jq -c .state)" "null"
OUT="$(BEADS_ACTOR="Pat Doe" _t state st-1 blocked --on "Security sign-off" --until 2026-12-01)"
_eq "state prints the stored object"         "$(jq -r '"\(.state)|\(.on)|\(.until)|\(.by)"' <<<"$OUT")" "blocked|Security sign-off|2026-12-01|Pat Doe"
S="$(_t get st-1 | jq -c .state)"
_eq "get carries the normalized state"       "$(jq -r '"\(.state)|\(.on)|\(.until)|\(.why)"' <<<"$S")" "blocked|Security sign-off|2026-12-01|null"
_has "…stamped with when it was set"         "$(jq -r .at <<<"$S")" "T"
_eq "list carries it too, no per-task call"  "$(_t list | jq -r '.[] | select(.id=="st-1") | .state.state')" "blocked"
_eq "an unknown state name is refused"       "$(_t state st-1 snoozing >/dev/null 2>&1; echo $?)" "1"
_eq "blocked needs --on"                     "$(_t state st-1 blocked >/dev/null 2>&1; echo $?)" "1"
_eq "paused needs --why"                     "$(_t state st-1 paused >/dev/null 2>&1; echo $?)" "1"
_eq "waiting-until needs --until"            "$(_t state st-1 waiting-until >/dev/null 2>&1; echo $?)" "1"
_eq "until must be an ISO date"              "$(_t state st-1 waiting-until --until soon >/dev/null 2>&1; echo $?)" "1"
_eq "…and a refused call leaves the old state" "$(_t get st-1 | jq -r .state.state)" "blocked"
_eq "a flag with no value fails, never hangs" "$(_t state st-1 working --on >/dev/null 2>&1; echo $?)" "1"
_eq "an unknown id exits 3"                  "$(_t state nope-1 working >/dev/null 2>&1; echo $?)" "3"

_t state st-1 waiting-on-me --why "pick a storage layout" >/dev/null
_eq "waiting-on-me claims an open task"      "$(_t get st-1 | jq -r .status)" "in_progress"
_t label-add st-1 needs-decision
_t state st-1 working --on "worker session" >/dev/null
_eq "leaving waiting-on-me clears needs-decision" "$(_t label-list st-1 | jq -r 'index("needs-decision") == null')" "true"
_t label-add st-1 needs-decision
_t state st-1 paused --why "user stopped the CI wait" >/dev/null
_eq "…but only when it was waiting-on-me"    "$(_t label-list st-1 | jq -r 'index("needs-decision") != null')" "true"
_t state st-1 waiting-on-me --why "two choices" >/dev/null
SD="$(_t decide st-1 --question "Which layout?")"
_t state st-1 working --on "worker session" >/dev/null
_eq "…and never while a decision with an id is open" "$(_t label-list st-1 | jq -r 'index("needs-decision") != null')" "true"
_t resolve st-1 "$SD" >/dev/null
_eq "waiting-on-action needs --on (the action)" "$(_t state st-1 waiting-on-action >/dev/null 2>&1; echo $?)" "1"
OUT="$(_t state st-1 waiting-on-action --on "run the import once, then I check its logs")"
_eq "waiting-on-action carries the action verbatim" "$(_t get st-1 | jq -r '"\(.state.state)|\(.state.on)"')" \
  "waiting-on-action|run the import once, then I check its logs"
_mkissue st-4 open
_t state st-4 waiting-on-action --on "restart the router" >/dev/null
_eq "waiting-on-action claims an open task"  "$(_t get st-4 | jq -r .status)" "in_progress"
_eq "clear prints null"                      "$(_t state st-1 clear)" "null"
_eq "…and removes the state"                 "$(_t get st-1 | jq -c .state)" "null"
_eq "clear takes no options"                 "$(_t state st-1 clear --why x >/dev/null 2>&1; echo $?)" "1"

_mkissue st-2 closed
jq -c '.metadata = {baton_state: "{\"state\":\"waiting-on-review\",\"on\":\"#131\"}"}' "$STUBDB/st-2.json" >"$STUBDB/st-2.t" && mv "$STUBDB/st-2.t" "$STUBDB/st-2.json"
ERR="$(_t state st-2 working 2>&1 >/dev/null)"; RC=$?
_eq  "a closed task refuses a state write with exit 5 (CLOSED), not 1" "$RC" "5"
_has "…warning that names the task and that it is closed" "$ERR" "WARNING st-2 is closed"
_has "…says what was refused"                "$ERR" "refused to set its declared state to 'working'"
_has "…and how to apply it anyway"           "$ERR" "-f/--force"
_eq  "…and changes nothing"                  "$(_t get st-2 | jq -r .state.state)" "waiting-on-review"
ERR="$(_t state st-2 clear 2>&1 >/dev/null)"; RC=$?
_eq  "an unforced clear is refused the same way" "$RC" "5"
_has "…naming the clear"                     "$ERR" "refused to clear its declared state"
_eq  "a bad state name on a closed task is still a refused value (1)" \
     "$(_t state st-2 snoozing >/dev/null 2>&1; echo $?)" "1"
_eq  "--force applies a state to a closed task" \
     "$(_t state st-2 --force done-pending-cleanup | jq -r .state)" "done-pending-cleanup"
_eq  "…and it reads back"                    "$(_t get st-2 | jq -r .state.state)" "done-pending-cleanup"
_eq  "…without reopening the task"           "$(_t get st-2 | jq -r .status)" "closed"
_t state st-2 waiting-on-action --on "x" -f >/dev/null
_eq  "-f works after the options too, and never claims a closed task" "$(_t get st-2 | jq -r .status)" "closed"
_eq  "clear --force settles a stale state"   "$(_t state st-2 clear --force)" "null"
_eq  "…and removes it"                       "$(_t get st-2 | jq -c .state)" "null"
_mkissue st-5 open
_t state st-5 paused --why -f >/dev/null
_eq  "--why -f is a reason, not a force"     "$(_t get st-5 | jq -r .state.why)" "-f"
_eq  "--force on an open task is harmless"   "$(_t state st-5 -f working | jq -r .state)" "working"
_eq  "an open task needs no --force"         "$(_t state st-5 blocked --on y >/dev/null 2>&1; echo $?)" "0"
_mkissue st-3 open
jq -c '.metadata = {baton_state: "not json"}' "$STUBDB/st-3.json" >"$STUBDB/st-3.t" && mv "$STUBDB/st-3.t" "$STUBDB/st-3.json"
_eq "an unreadable stored state is unknown, never none" "$(_t get st-3 | jq -r .state.state)" "unknown"
jq -c '.metadata = {baton_state: "{\"state\":\"hibernating\"}"}' "$STUBDB/st-3.json" >"$STUBDB/st-3.t" && mv "$STUBDB/st-3.t" "$STUBDB/st-3.json"
_eq "…and so is a state name outside the vocabulary"    "$(_t get st-3 | jq -r .state.state)" "unknown"
_eq "state is advertised in capabilities"    "$(_t capabilities | jq -r '.verbs | index("state") != null')" "true"

echo
echo "list --status active: every non-closed task"
_mkissue act-b blocked; _mkissue act-d deferred; _mkissue act-c closed
A="$(_t list --status active | jq -c '[.[] | .id] ')"
_has "blocked is included"   "$A" '"act-b"'
_has "deferred is included"  "$A" '"act-d"'
case "$A" in *'"act-c"'*) _bad "closed is not" "$A" ;; *) _ok "closed is not" ;; esac

echo
echo "decisions: ids, several per task, questions are not answers, clock-stamped"

# The failures this replaces, each pinned: a second decision hid the first; any later ANSWER note
# cleared one; a user question counted as the answer. Each is a case below.
_mkissue task-dec in_progress
_labels() { _t label-list "$1" | jq -r 'join(",")'; }
D1="$(_t decide task-dec --question "Merge #12 now?" --option "merge and finish" --option "keep open" --rec 2 --by orchestrator)"
D2="$(_t decide task-dec --question "Which docs page?" --option README --option DESIGN)"
_eq "decide prints a decision id"                 "$([[ "$D1" =~ ^d[0-9a-f]{6,12}$ ]] && echo ok)" "ok"
_eq "…a different one for a second decision"      "$([ "$D1" != "$D2" ] && echo distinct)" "distinct"
_eq "two open decisions on one task are both listed" "$(_t decisions task-dec | jq -r 'map(.id)|join(",")')" "$D1,$D2"
_eq "the fields come back structured" \
    "$(_t decisions task-dec | jq -r '.[0] | "\(.question)|\(.options|join("/"))|\(.recommendation)|\(.status)|\(.asked_by)"')" \
    "Merge #12 now?|merge and finish/keep open|2|open|orchestrator"
_eq "asked_at is the clock's, never the caller's" \
    "$(_t decisions task-dec | jq -r '.[0].asked_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T")')" "true"
_has "decide sets needs-decision" "$(_labels task-dec)" "needs-decision"

# A free-text note — even one spelled like the old ANSWER — cannot hide a decision.
_t note task-dec "ANSWER (orchestrator): created follow-ups" >/dev/null 2>&1
_eq "a later ANSWER-shaped note hides nothing" "$(_t decisions task-dec | jq 'length')" "2"

_t reply task-dec "$D1" --kind question --text "what does keep open change?" --by user --via fermata
_eq "a question keeps the decision open" "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.status')" "open"
_eq "…and is shown as awaiting a reply" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.pending_question.text')" "what does keep open change?"
_t reply task-dec "$D1" --kind response --text "it parks the task" --by orchestrator
_eq "a response hands it back to the user (no pending question)" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|"\(.status)|\(.pending_question)"')" "open|null"
_t reply task-dec "$D1" --kind answer --text "Option 1: merge and finish" --by user --via fermata
_eq "an answer marks it answered, waiting on the orchestrator" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|"\(.status)|\(.answer.text)|\(.answered_at != null)"')" \
    "answered|Option 1: merge and finish|true"
_eq "…and leaves the other decision alone" \
    "$(_t decisions task-dec | jq -r --arg d "$D2" '.[]|select(.id==$d)|.status')" "open"
_eq "the reply records its channel" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.replies[-1].via')" "fermata"

# An answer about something else is taken back: the decision is the user's again, history kept.
_t reply task-dec "$D1" --kind reopen --text "that was about the kiosk" --by orchestrator
_eq "a reopen sends an answered decision back to open" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|"\(.status)|\(.answered_at)|\(.pending_question)"')" "open|null|null"
_eq "…keeping the answer and the reason in its replies" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.replies[-2:]|map(.kind)|join(",")')" "answer,reopen"
OUT="$(_t reply task-dec "$D1" --kind reopen --text again 2>&1)"; RC=$?
_eq  "a reopen on an open decision is not an error" "$RC" "0"
_has "…but says so" "$OUT" "already open"
_eq "…and records nothing" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.replies|length')" "4"
_t reply task-dec "$D1" --kind answer --text "Option 1: merge and finish" --by user --via fermata
_eq "a new answer after a reopen marks it answered again" \
    "$(_t decisions task-dec | jq -r --arg d "$D1" '.[]|select(.id==$d)|.status')" "answered"

_t resolve task-dec "$D1" --outcome "merged" --by orchestrator
_eq "resolved decisions drop out of the default list" "$(_t decisions task-dec | jq -r 'map(.id)|join(",")')" "$D2"
_eq "…but --all still has them, with the outcome" \
    "$(_t decisions task-dec --all | jq -r --arg d "$D1" '.[]|select(.id==$d)|"\(.status)|\(.outcome)"')" "resolved|merged"
_has "needs-decision stays while one is unresolved" "$(_labels task-dec)" "needs-decision"
OUT="$(_t resolve task-dec "$D1" 2>&1)"; RC=$?
_eq  "resolving twice is not an error" "$RC" "0"
_has "…but says so" "$OUT" "already resolved"
OUT="$(_t reply task-dec "$D1" --kind answer --text late 2>&1)"; RC=$?
_eq  "a reply to a resolved decision is refused" "$RC" "1"
_t resolve task-dec "$D2"
_eq "resolving the last one clears needs-decision" "$(_labels task-dec | grep -c needs-decision)" "0"

OUT="$(_t reply task-dec d0000000 --kind answer --text x 2>&1)"; RC=$?
_eq  "a reply to an unknown decision exits 3" "$RC" "3"
OUT="$(_t reply task-dec "$D2" --kind maybe --text x 2>&1)"; RC=$?
_eq  "an unknown reply kind is refused" "$RC" "1"
OUT="$(_t decide task-dec --question q --option a --rec 3 2>&1)"; RC=$?
_eq  "a numeric --rec naming no option is refused" "$RC" "1"
OUT="$(_t decide task-dec --option a 2>&1)"; RC=$?
_eq  "decide without --question is refused" "$RC" "1"
OUT="$(_t decide no-such-task --question q 2>&1)"; RC=$?
_eq  "decide on an unknown task exits 3" "$RC" "3"
_t decide task-dec --question "given id" --id d1234567 >/dev/null
OUT="$(_t decide task-dec --question "again" --id d1234567 2>&1)"; RC=$?
_eq  "an --id that already exists is refused" "$RC" "1"
# A replacement question closes the one it replaces, in the same call (jbh-1qrz: a session that
# moved on to a newer question left the older one open, and every reader counted both).
_mkissue task-sup in_progress
S1="$(_t decide task-sup --question "Swing left or right?" --option left --option right --by session)"
S2="$(_t decide task-sup --question "Which hinge?" --option pin --option clip --by session)"
S3="$(_t decide task-sup --question "Swing which way, now that it is on edge?" --option up --option down \
        --supersedes "$S1" --supersedes "$S2" --by session)"
_eq "decide --supersedes prints only the new id" "$([[ "$S3" =~ ^d[0-9a-f]{6,12}$ ]] && echo ok)" "ok"
_eq "…leaves only the new decision unresolved" "$(_t decisions task-sup | jq -r 'map(.id)|join(",")')" "$S3"
_eq "…resolves each old one as superseded by it" \
    "$(_t decisions task-sup --all | jq -r --arg n "$S3" '[.[] | select(.superseded_by == $n) | "\(.status)|\(.outcome)|\(.resolved_by)"] | unique | join(";")')" \
    "resolved|superseded by $S3|session"
_eq "…and the new one names what it replaces" \
    "$(_t decisions task-sup | jq -r '.[0].supersedes | sort | join(",")')" "$(printf '%s\n' "$S1" "$S2" | sort | paste -sd, -)"
_eq "a decision that supersedes nothing says so as an empty list" \
    "$(_t decisions task-sup --all | jq -r --arg d "$S1" '.[]|select(.id==$d)|"\(.supersedes|length)|\(.superseded_by == null)"')" "0|false"
_has "needs-decision stays: the replacement is open" "$(_labels task-sup)" "needs-decision"
S4="$(_t decide task-sup --question "Again?" --supersedes "$S1" --supersedes "$S3")"
_eq "superseding an already-resolved one leaves its outcome alone" \
    "$(_t decisions task-sup --all | jq -r --arg d "$S1" '.[]|select(.id==$d)|.superseded_by')" "$S3"
_eq "…and still closes the open one" "$(_t decisions task-sup | jq -r 'map(.id)|join(",")')" "$S4"
N="$(_t decisions task-sup --all | jq length)"
OUT="$(_t decide task-sup --question "Typo?" --supersedes d0000000 2>&1)"; RC=$?
_eq  "superseding an unknown decision exits 3" "$RC" "3"
_eq  "…and writes nothing" "$(_t decisions task-sup --all | jq length)" "$N"
OUT="$(_t decide task-sup --question "Bad?" --supersedes nope 2>&1)"; RC=$?
_eq  "a --supersedes that is not a decision id is refused" "$RC" "1"

_eq "a decide flag with no value fails rather than hanging" \
    "$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" _rc bash "$TRACKER" --type beads --tracker "$TMP/tracker-dir" decide task-dec --question)" "1"
_eq "…and a reply flag" \
    "$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" _rc bash "$TRACKER" --type beads --tracker "$TMP/tracker-dir" reply task-dec d1234567 --text)" "1"
_eq "…and is advertised in capabilities" \
    "$(_t capabilities | jq -r '[.verbs[] | select(. == "decide" or . == "reply" or . == "resolve" or . == "decisions")] | length')" "4"

echo
echo "the decision fold, directly"
. "$HERE/tracker/lib-decisions.sh"
_dfold() { printf '%s' "$1" | _dec_fold; }
_ev() { jq -cn --arg at "$1" --argjson e "$2" '{text: ({baton:"decision", v:1} + $e | tojson), created_at:$at}'; }
STREAM="[$(_ev 2026-01-01T00:00:01Z '{"decision":"daaaaaa","event":"open","question":"q"}'),
  {\"text\":\"plain prose\",\"created_at\":\"2026-01-01T00:00:02Z\"},
  {\"text\":\"{\\\"baton\\\":\\\"branch\\\",\\\"branch\\\":\\\"b\\\"}\",\"created_at\":\"2026-01-01T00:00:03Z\"},
  $(_ev 2026-01-01T00:00:04Z '{"decision":"dbbbbbb","event":"reply","kind":"answer","text":"orphan"}'),
  $(_ev 2026-01-01T00:00:05Z '{"decision":"daaaaaa","event":"reply","kind":"question","text":"why?"}'),
  $(_ev 2026-01-01T00:00:05Z '{"decision":"daaaaaa","event":"reply","kind":"response","text":"because"}')]"
_eq "prose, registry entries and orphan replies are skipped" "$(_dfold "$STREAM" | jq -r 'map(.id)|join(",")')" "daaaaaa"
_eq "a response in the same second as the question still answers it" \
    "$(_dfold "$STREAM" | jq -r '.[0].pending_question')" "null"
STREAM2="[$(_ev 2026-01-01T00:00:01Z '{"decision":"daaaaaa","event":"open","question":"q"}'),
  $(_ev 2026-01-01T00:00:02Z '{"decision":"daaaaaa","event":"reply","kind":"answer","text":"yes"}'),
  $(_ev 2026-01-01T00:00:03Z '{"decision":"daaaaaa","event":"reply","kind":"question","text":"wait, what about x?"}')]"
_eq "a question after an answer reopens it" "$(_dfold "$STREAM2" | jq -r '.[0] | "\(.status)|\(.pending_question.text)|\(.answer.text)"')" \
    "open|wait, what about x?|yes"
STREAM3="[$(_ev 2026-01-01T00:00:01Z '{"decision":"daaaaaa","event":"open","question":"q"}'),
  $(_ev 2026-01-01T00:00:02Z '{"decision":"daaaaaa","event":"reply","kind":"question","text":"why?"}'),
  $(_ev 2026-01-01T00:00:03Z '{"decision":"daaaaaa","event":"reply","kind":"answer","text":"open the kiosk"}'),
  $(_ev 2026-01-01T00:00:03Z '{"decision":"daaaaaa","event":"reply","kind":"reopen","text":"not an answer"}')]"
_eq "a reopen in the same second as the answer still reopens it, with no pending question" \
    "$(_dfold "$STREAM3" | jq -r '.[0] | "\(.status)|\(.pending_question)|\(.answered_at)"')" "open|null|null"
# =============================================================================================
echo
echo "state write-through: every write verb updates the task's file in the state directory"
# The tracker owner's write (references/state.md). Runs the real baton-hook binary: $BATON_HOOK_BIN,
# else built from this checkout.
if [ -z "${BATON_HOOK_BIN:-}" ]; then
  ROOT="$(cd "$HERE/../.." && pwd)"
  cargo build -q --manifest-path "$ROOT/Cargo.toml" -p baton-hook \
    || { echo "cargo build failed" >&2; exit 2; }
  BATON_HOOK_BIN="$ROOT/target/debug/baton-hook"
fi
WTCTX="$TMP/wt-context.json"
jq -n --arg d "$TMP/tracker-dir" '{name:"wt", task_tracking:{type:"beads", dir:$d}}' >"$WTCTX"
WTSTATE="$TMP/wt-state"
WTDIR="$WTSTATE/baton/contexts/wt/tasks"
_w() { # the seam with a named context and the state directory under $TMP
  STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$BATON_HOOK_BIN" \
    bash "$TRACKER" --context "$WTCTX" "$@"
}
_f() { jq -r "$2" "$WTDIR/$1.json" 2>/dev/null; }

_mkissue wt-1 open
OUT="$(_w note wt-1 "just a note" 2>&1)"; RC=$?
_eq "a write on an inactive task succeeds"            "$RC" "0"
_eq "and makes no task file for it"                  "$([ -e "$WTDIR/wt-1.json" ] && echo yes || echo no)" "no"
_w claim wt-1 >/dev/null 2>&1
_eq "claim makes it active: the file has the tracker part" "$(_f wt-1 '.tracker.status')" "in_progress"
_eq "  at schema 2, observed now"                    "$(_f wt-1 '.schema, (.tracker.observed_at | length > 0)' | tr '\n' ,)" "2,true,"
_eq "  and the tracker write is not local activity"  "$(_f wt-1 '.last_activity.what')" "created"
DID="$(_w decide wt-1 --question "Which way?" --option left --option right --rec 1 2>/dev/null)"
_eq "decide still prints only the decision id"       "$(printf '%s' "$DID" | grep -c '^d[0-9a-f]*$')" "1"
_eq "decide writes the decisions part"               "$(_f wt-1 '.decisions.items[0] | "\(.id) \(.status)"')" "$DID open"
_has "  and the tracker part sees needs-decision"    "$(_f wt-1 '.tracker.labels | join(",")')" "needs-decision"
_w reply wt-1 "$DID" --kind answer --text left >/dev/null 2>&1
_eq "reply updates it"                               "$(_f wt-1 '.decisions.items[0].status')" "answered"
_w record-branch wt-1 --repo widgets --branch wt-1-x --worktree /wt/x >/dev/null 2>&1
_eq "record-branch writes the branches part"         "$(_f wt-1 '.branches.items[0] | "\(.repo) \(.branch) \(.status)"')" "widgets wt-1-x open"
_w update-branch wt-1 wt-1-x status=pr-open pr=7 >/dev/null 2>&1
_eq "update-branch updates it"                       "$(_f wt-1 '.branches.items[0] | "\(.status) \(.pr)"')" "pr-open 7"
_w label-add wt-1 shiny >/dev/null 2>&1
_has "label-add reaches the tracker part"            "$(_f wt-1 '.tracker.labels | join(",")')" "shiny"
_w close wt-1 --reason done >/dev/null 2>&1
_eq "close updates the file it already has"          "$(_f wt-1 '.tracker.status')" "closed"

NEW="$(_w create "Fresh one" 2>/dev/null)"
_eq "create still prints only the new id"            "$(printf '%s' "$NEW" | grep -c '^stub-[0-9]*$')" "1"
_eq "  and an open task gets no file"                "$([ -e "$WTDIR/$NEW.json" ] && echo yes || echo no)" "no"
_w state "$NEW" paused --why later >/dev/null 2>&1
_eq "a declared state makes it active"               "$(_f "$NEW" '.tracker.state.state')" "paused"

_mkissue wt-2 open
BATON_STATE_WRITE_THROUGH=off _w claim wt-2 >/dev/null 2>&1
_eq "BATON_STATE_WRITE_THROUGH=off skips it"         "$([ -e "$WTDIR/wt-2.json" ] && echo yes || echo no)" "no"
STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$BATON_HOOK_BIN" \
  bash "$TRACKER" --type beads --tracker "$TMP/tracker-dir" label-add wt-2 x >/dev/null 2>&1
_eq "no context, no state directory to write"        "$([ -e "$WTDIR/wt-2.json" ] && echo yes || echo no)" "no"

printf '#!/bin/sh\necho "disk on fire" >&2\nexit 1\n' >"$TMP/failing-hook"; chmod +x "$TMP/failing-hook"
OUT="$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$TMP/failing-hook" \
  bash "$TRACKER" --context "$WTCTX" claim wt-2 2>"$TMP/wt-err")"; RC=$?
_eq "a failed state write never fails the tracker write" "$RC" "0"
_eq "  which happened"                               "$(_t get wt-2 | jq -r .status)" "in_progress"
_has "  and it is reported"                          "$(cat "$TMP/wt-err")" "state write-through for wt-2 failed (the claim itself succeeded): disk on fire"
printf '#!/bin/sh\necho "baton-hook state: unknown state verb '"'"'observe'"'"'" >&2\nexit 1\n' >"$TMP/old-hook"; chmod +x "$TMP/old-hook"
STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$TMP/old-hook" \
  bash "$TRACKER" --context "$WTCTX" label-add wt-2 y >/dev/null 2>"$TMP/wt-err"
_eq "a binary older than the plugin is skipped silently" "$(cat "$TMP/wt-err")" ""

# The event log (state.md, "events/"): a decision's question and answer, once each.
_e() { jq -rs "$2" "$WTSTATE/baton/contexts/wt/events/$1.jsonl" 2>/dev/null; }
_eq "decide logged one question event, with its decision id" \
    "$(_e wt-1 'map(select(.kind == "question")) | map("\(.text)|\(.options | join("/"))|\(.decision)|\(.source)") | join(";")')" \
    "Which way?|left/right|$DID|tracker"
_eq "reply --kind answer logged the matching answer event" \
    "$(_e wt-1 'map(select(.kind == "answer")) | map("\(.text)|\(.decision)|\(.from)") | join(";")')" "left|$DID|person"
_mkissue wt-3 open
D3="$(_w decide wt-3 --question "Ship it?" --option yes --option no 2>/dev/null)"
_w reply wt-3 "$D3" --kind question --text "what breaks?" >/dev/null 2>&1
_w reply wt-3 "$D3" --text yes --via fermata --kind answer >/dev/null 2>&1
_eq "a question about a decision is no answer; one through a frontend is the reader's" \
    "$(_e wt-3 'map("\(.kind):\(.from // "")") | join(",")')" "question:,answer:reader"
cat >"$TMP/mid-hook" <<'MID'
#!/bin/sh
case " $* " in *" --asked "*) echo "baton-hook state: unknown option '--asked'" >&2; exit 1 ;; esac
echo "$*" >>"$MID_LOG"
MID
chmod +x "$TMP/mid-hook"
MID_LOG="$TMP/mid.log" STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$TMP/mid-hook" \
  bash "$TRACKER" --context "$WTCTX" decide wt-3 --question "Again?" >/dev/null 2>"$TMP/wt-err"
_eq "a binary without the event flags still gets the snapshot, silently" \
    "$(grep -c 'state observe' "$TMP/mid.log"):$(cat "$TMP/wt-err")" "1:"

echo
echo "ask: the question, the decision and the declared state in one call"
_mkissue wt-4 open
OUT="$(_w ask wt-4 --question "Merge #12 now?" --option "Merge: checks are green" --option "Wait" --rec 1 --by session 2>"$TMP/wt-err")"; RC=$?
WANT="Merge #12 now?

1. Merge: checks are green (recommended)
2. Wait

Reply with a number, or your own answer."
_eq "ask prints exactly the question block"          "$RC:$OUT" "0:$WANT"
D4="$(_f wt-4 '.decisions.items[0].id')"
_has "  and names the decision on stderr"            "$(cat "$TMP/wt-err")" "recorded as $D4 on wt-4"
_eq "  the decision is open, with the recommendation" \
    "$(_f wt-4 '.decisions.items[0] | "\(.status)|\(.recommendation)|\(.asked_by)"')" "open|1|session"
_eq "  the task waits on the user, and says for what" "$(_f wt-4 '.tracker.state | "\(.state)|\(.why)"')" "waiting-on-me|Merge #12 now?"
_eq "  and one question event is logged"             "$(_e wt-4 'map(.kind + ":" + .decision) | join(",")')" "question:$D4"
OUT="$(_w ask wt-4 --question "**Merge #12  now?**" --option a --option b --by turn-end --unless-asked-since 2099-01-01T00:00:00Z 2>"$TMP/wt-err")"; RC=$?
_eq "the guard skips a question that is already open" "$RC:$OUT:$(_f wt-4 '.decisions.items | length')" "0::1"
_has "  and says which"                              "$(cat "$TMP/wt-err")" "already recorded on wt-4 as $D4"
_w ask wt-4 --question "Other words" --option "merge: checks are green (recommended)" --option wait --unless-asked-since 2099-01-01T00:00:00Z >/dev/null 2>&1
_eq "  or one with the same options"                 "$(_f wt-4 '.decisions.items | length')" "1"
_w ask wt-4 --question "Another?" --option x --by turn-end --unless-asked-since 2020-01-01T00:00:00.5Z >/dev/null 2>&1
_eq "  or anything the session asked since then"     "$(_f wt-4 '.decisions.items | length')" "1"
_w ask wt-4 --question "Another?" --option x --by turn-end --unless-asked-since 2099-01-01T00:00:00Z >/dev/null 2>&1
_eq "  and records one nobody did"                   "$(_f wt-4 '.decisions.items | length')" "2"
_w ask wt-4 --question "And this?" --option y --by turn-end --unless-asked-since 2020-01-01T00:00:00Z >/dev/null 2>&1
_eq "  (still: the session's own record is in range)" "$(_f wt-4 '.decisions.items | length')" "2"
_w ask wt-4 --question "Instead?" --option z --supersedes "$D4" >/dev/null 2>&1
_eq "ask passes --supersedes on"                     "$(_f wt-4 ".decisions.items[] | select(.id == \"$D4\") | .status")" "resolved"
_mkissue wt-5 closed
_w ask wt-5 --question "Q?" --option a >/dev/null 2>&1; RC=$?
_eq "ask on a closed task is refused (exit 5), with nothing recorded" "$RC:$(_w decisions wt-5 --all | jq length)" "5:0"
_w ask no-such-task --question "Q?" --option a >/dev/null 2>&1; RC=$?
_eq "ask on an unknown task exits 3"                 "$RC" "3"
_mkissue wt-6 open
for BAD in "--question Q?" "--option a" "--question Q? --option a --rec 2" "--question Q? --option a --rec x" "--question Q? --option a --nope 1"; do
  OUT="$(_w ask wt-6 $BAD 2>/dev/null)"; RC=$?
  _eq "ask $BAD is refused, printing no question"    "$RC:$OUT" "1:"
done
_eq "  and none of them recorded anything"           "$(_w decisions wt-6 --all | jq length)" "0"
OUT="$(STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" XDG_STATE_HOME="$WTSTATE" BATON_HOOK_BIN="$BATON_HOOK_BIN" \
  bash "$TRACKER" --context - ask wt-6 --question "Piped?" --option a 2>/dev/null <"$WTCTX" | head -1)"
_eq "ask works with the context on stdin"            "$OUT:$(_f wt-6 '.tracker.state.state')" "Piped?:waiting-on-me"
OUT="$(_w decide no-such-task --question "Q?" 2>/dev/null)"; RC=$?
_eq "a failed tracker write keeps its exit status"   "$RC" "3"
_eq "  and writes nothing"                           "$([ -e "$WTDIR/no-such-task.json" ] && echo yes || echo no)" "no"

# =============================================================================================
echo
echo "upkeep (jbh-nnz4: any embedded-Dolt journal makes every bd open slow)"

UPD="$TMP/upkeep/.beads"; mkdir -p "$UPD"
NOMS="$UPD/embeddeddolt/db/.dolt/noms"; JRN="$NOMS/vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv"
_u() { STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bash "$TRACKER" --type beads --tracker "$UPD" "$@"; }
_grow() { mkdir -p "$NOMS"; head -c "$1" /dev/zero >"$JRN"; }
_gcs() { if [ -f "$STUBDB/.gc_calls" ]; then wc -l <"$STUBDB/.gc_calls" | tr -d ' '; else echo 0; fi; }
_lastgc() { tail -1 "$STUBDB/.gc_calls" 2>/dev/null; }
rm -f "$STUBDB/.gc_calls"

_eq "a store that is not embedded Dolt is never due"   "$(_u upkeep --check | jq -c '[.due, .journal_bytes]')" '[false,null]'
_eq "  and upkeep runs nothing"                        "$(_u upkeep | jq -r .ran):$(_gcs)" "false:0"
mkdir -p "$NOMS"
_eq "an embedded store with no journal reads as 0 bytes, and is not due" "$(_u upkeep --check | jq -c '[.due, .journal_bytes]')" '[false,0]'
_grow 1024
_eq "any journal at all is due (one write costs every later bd open ~1.3 s)" "$(_u upkeep --check | jq -r .due)" "true"
_eq "  and --check alone runs nothing"                 "$(_gcs)" "0"
OUT="$(_u upkeep)"; RC=$?
_eq "upkeep runs when due"                             "$RC:$(jq -r .ran <<<"$OUT")" "0:true"
_eq "  the first run is full: never decay, never compact or flatten" "$(_lastgc)" "--skip-decay --full --force"
_eq "  the journal is folded"                          "$([ -e "$JRN" ] && echo yes || echo no)" "no"
_has "  and the outcome says what it did"              "$(jq -r .detail <<<"$OUT")" "Dolt GC: complete"
_grow 1024
_has "a second run inside the interval is not due"     "$(_u upkeep | jq -r .reason)" "the last upkeep was"
_eq "  so it ran nothing"                              "$(_gcs)" "1"
_eq "--force runs anyway"                              "$(_u upkeep --force | jq -r .ran):$(_gcs)" "true:2"
_eq "  light, with a full GC already done today"       "$(_lastgc)" "--skip-decay --force"

export BATON_UPKEEP_MIN_INTERVAL=0
_grow 1024; touch "$STUBDB/.gc_fail"
OUT="$(_u upkeep 2>"$TMP/up-err")"; RC=$?
_eq "bd reporting no completed GC fails upkeep (bd exits 0 there)" "$RC" "1"
_has "  and says why"                                  "$(cat "$TMP/up-err")" "disk on fire"
rm -f "$STUBDB/.gc_fail"
UPH="$(ls "$XDG_STATE_HOME"/baton/upkeep/ | sed -n 's/\.last$//p' | head -1)"; UPH="$XDG_STATE_HOME/baton/upkeep/$UPH"
mkdir "$UPH.lock"
_eq "a run already holding the lock is left alone"     "$(_u upkeep | jq -r .reason):$(_gcs)" "already running:3"
rm -rf "$UPH.lock"

_grow 1024
S0="$SECONDS"; BATON_UPKEEP_QUIET=2 _u upkeep --settle >/dev/null
_eq "--settle waits for the journal to go quiet first" "$([ $((SECONDS - S0)) -ge 1 ] && echo waited || echo did-not)" "waited"
_grow 1024
S0="$SECONDS"; BATON_UPKEEP_QUIET=60 BATON_UPKEEP_SETTLE_MAX=2 _u upkeep --settle >/dev/null
_eq "  but no longer than its cap"                     "$([ $((SECONDS - S0)) -le 4 ] && echo capped || echo not-capped)" "capped"

printf '{"name":"up","task_tracking":{"type":"beads","dir":"%s","upkeep":false}}' "$UPD" >"$TMP/up-ctx.json"
_ux() { STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" bash "$TRACKER" --context "$TMP/up-ctx.json" "$@"; }
_grow 1024
_has "upkeep: false turns automatic upkeep off"        "$(_ux upkeep | jq -r .reason)" "automatic upkeep is off"
_eq "  while --force still runs"                       "$(_ux upkeep --force | jq -r .ran)" "true"
_has "capabilities lists upkeep"                       "$(_u capabilities | jq -c .verbs)" '"upkeep"'

# The kick: a write starts upkeep in the background, and the caller does not wait for it.
export BATON_UPKEEP_QUIET=0
_mkissue up-1 open
_grow 1024; echo 3 >"$STUBDB/.gc_sleep"; N0="$(_gcs)"
S0="$SECONDS"; OUT="$(BATON_STATE_WRITE_THROUGH=off _u label-add up-1 x)"; RC=$?
_eq "a write returns without waiting for the upkeep it kicked" "$RC:$([ $((SECONDS - S0)) -lt 3 ] && echo fast || echo slow)" "0:fast"
UPLOG="$XDG_STATE_HOME/baton/upkeep/upkeep.log"
for _ in $(seq 1 40); do grep -q '"ran": true' "$UPLOG" 2>/dev/null && break; sleep 0.25; done
_eq "  which then ran"                                 "$(( $(_gcs) - N0 ))" "1"
_has "  and was logged"                                "$(cat "$UPLOG" 2>/dev/null)" '"ran": true'
rm -f "$STUBDB/.gc_sleep"
_grow 1024; N0="$(_gcs)"
BATON_STATE_WRITE_THROUGH=off BATON_TRACKER_UPKEEP=off _u label-add up-1 y >/dev/null; sleep 1
_eq "BATON_TRACKER_UPKEEP=off kicks nothing"           "$(( $(_gcs) - N0 ))" "0"
rm -f "$JRN"; N0="$(_gcs)"
BATON_STATE_WRITE_THROUGH=off _u label-add up-1 z >/dev/null; sleep 1
_eq "a write with nothing due runs no gc"              "$(( $(_gcs) - N0 ))" "0"
unset BATON_UPKEEP_MIN_INTERVAL BATON_UPKEEP_QUIET

# =============================================================================================
echo
echo "read cache (jbh-j8az: many sessions queueing on one store)"

RCD="$TMP/rc/.beads"; mkdir -p "$RCD"
_rc() { STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" BATON_STATE_WRITE_THROUGH=off BATON_TRACKER_UPKEEP=off \
          bash "$TRACKER" --type beads --tracker "$RCD" "$@"; }
_shows() { wc -l <"$STUBDB/.shows" | tr -d ' '; }
_mkissue rc-1 open

A="$(_rc get rc-1)"; N0="$(_shows)"
B="$(_rc get rc-1)"
_eq "a second get is served from the cache"            "$(( $(_shows) - N0 ))" "0"
_eq "  byte for byte what the backend said"            "$B" "$A"
OUT="$(_rc get rc-nope 2>"$TMP/rc-err")"; RC1=$?; E1="$(cat "$TMP/rc-err")"; N0="$(_shows)"
OUT="$(_rc get rc-nope 2>"$TMP/rc-err")"; RC2=$?
_eq "not found is cached too, exit 3 and all"         "$RC1:$RC2:$(( $(_shows) - N0 ))" "3:3:0"
_eq "  with its message on stderr"                     "$(cat "$TMP/rc-err")" "$E1"
# A big answer (a real `list --status active` is ~700 KB) is served as fast as a small one: an
# entry's body is never split in a shell variable, which bash does in quadratic time.
_mkissue rc-big open
jq -c --arg d "$(head -c 800000 /dev/zero | tr '\0' x)" '.description = $d' "$STUBDB/rc-big.json" >"$STUBDB/rc-big.t" \
  && mv "$STUBDB/rc-big.t" "$STUBDB/rc-big.json"
A="$(_rc get rc-big | wc -c)"; S0="$SECONDS"; B="$(_rc get rc-big | wc -c)"
_eq "a big entry is served whole, and fast"            "$B:$([ $((SECONDS - S0)) -le 2 ] && echo fast || echo slow)" "$A:fast"
_rc get-many rc-1 --with decisions >/dev/null; N0="$(_shows)"
_rc get-many rc-1 --with decisions >/dev/null
_eq "get-many is cached"                               "$(( $(_shows) - N0 ))" "0"

_rc label-add rc-1 cached-x >/dev/null
_has "a write through the seam invalidates it"         "$(_rc get rc-1 | jq -c .labels)" "cached-x"
_eq "  and get-many with it"                           "$(_rc get-many rc-1 --with decisions | jq -r '.[0].task.labels | index("cached-x") != null')" "true"
echo "outside" >>"$STUBDB/rc-1.labels"
_eq "a write around the seam is not seen while fresh"  "$(_rc get rc-1 | jq -r '.labels | index("outside") != null')" "false"
_eq "  --fresh reads the backend"                      "$(_rc --fresh get rc-1 | jq -r '.labels | index("outside") != null')" "true"
_eq "  and refreshes the entry"                        "$(_rc get rc-1 | jq -r '.labels | index("outside") != null')" "true"
echo "outside-2" >>"$STUBDB/rc-1.labels"
_eq "BATON_TRACKER_CACHE=off reads the backend"        "$(BATON_TRACKER_CACHE=off _rc get rc-1 | jq -r '.labels | index("outside-2") != null')" "true"
_eq "  and leaves the cache as it was"                 "$(_rc get rc-1 | jq -r '.labels | index("outside-2") != null')" "false"
_eq "an entry older than the TTL is read again"        "$(BATON_TRACKER_CACHE_TTL=0 _rc get rc-1 | jq -r '.labels | index("outside-2") != null')" "true"
echo "outside-3" >>"$STUBDB/rc-1.labels"
_rc sync --pull >/dev/null 2>&1
_eq "a sync invalidates it (other machines' writes)"   "$(_rc get rc-1 | jq -r '.labels | index("outside-3") != null')" "true"
echo "outside-4" >>"$STUBDB/rc-1.labels"
BATON_TRACKER_CACHE=off _rc label-add rc-1 y >/dev/null
_eq "a write with the cache off still invalidates it"  "$(_rc get rc-1 | jq -r '.labels | index("outside-4") != null')" "true"
OUT="$(_rc list --status bogus 2>/dev/null)"; RC=$?
_eq "a failed read is not cached"                      "$RC:$(ls "$XDG_CACHE_HOME"/baton/tracker/*/ | grep -c "^list,--status,bogus$")" "1:0"

ln -s "$TMP/rc" "$TMP/rc-link"
_rc get rc-1 >/dev/null
STUB_DB="$STUBDB" PATH="$STUBBIN:$PATH" BATON_STATE_WRITE_THROUGH=off BATON_TRACKER_UPKEEP=off \
  bash "$TRACKER" --type beads --tracker "$TMP/rc-link/.beads" label-add rc-1 via-link >/dev/null
_has "a write through another spelling of the tracker's path invalidates it" "$(_rc get rc-1 | jq -c .labels)" "via-link"

# A read that overlaps a write must not be served after it: it is stored under the generation it
# started with.
echo 2 >"$STUBDB/.show_sleep"
( _rc --fresh get rc-1 >/dev/null ) &
sleep 0.5
_rc label-add rc-1 during >/dev/null
wait
rm -f "$STUBDB/.show_sleep"
_eq "a read that overlapped a write is never served"   "$(_rc get rc-1 | jq -r '.labels | index("during") != null')" "true"

# Single flight: concurrent misses on one key run the backend once.
_rc label-add rc-1 sf >/dev/null
echo 1 >"$STUBDB/.show_sleep"; N0="$(_shows)"
for i in 1 2 3 4; do ( _rc get rc-1 >"$TMP/sf-$i" ) & done; wait
rm -f "$STUBDB/.show_sleep"
_eq "concurrent misses on one key read the store once" "$(( $(_shows) - N0 ))" "1"
_eq "  and all get its answer"                         "$(cat "$TMP"/sf-* | jq -s -c 'map(.labels | index("sf") != null) | unique')" "[true]"
# The same where mkdir tells every racer it made the directory, as uutils coreutils can.
_rc label-add rc-1 sf2 >/dev/null
mkdir "$TMP/liarbin"
printf '#!/usr/bin/env bash\n"%s" "$@" 2>/dev/null\nexit 0\n' "$(command -v mkdir)" >"$TMP/liarbin/mkdir"
chmod +x "$TMP/liarbin/mkdir"
echo 1 >"$STUBDB/.show_sleep"; N0="$(_shows)"
for i in 1 2 3 4; do ( PATH="$TMP/liarbin:$PATH" _rc get rc-1 >/dev/null ) & done; wait
rm -f "$STUBDB/.show_sleep"
_eq "  even when mkdir lets every racer win"           "$(( $(_shows) - N0 ))" "1"

# A reader that missed, then got the lock only after another reader had stored the answer and let go
# of it, must use that answer. The mkdir stub runs that other reader just before the lock is taken.
_rc label-add rc-1 late >/dev/null
mkdir "$TMP/latebin"; REAL_MKDIR="$(command -v mkdir)"
cat >"$TMP/latebin/mkdir" <<EOF
#!/usr/bin/env bash
case "\$*" in *.lock) [ -e "$TMP/late-done" ] || { : >"$TMP/late-done"; bash "$TRACKER" --type beads --tracker "$TMP/rc/.beads" get rc-1 >/dev/null; } ;; esac
exec "$REAL_MKDIR" "\$@"
EOF
chmod +x "$TMP/latebin/mkdir"; N0="$(_shows)"
OUT="$(PATH="$TMP/latebin:$PATH" _rc get rc-1)"
_eq "a lock taken after another reader's answer uses it" "$([ -e "$TMP/late-done" ] && echo raced):$(( $(_shows) - N0 )):$(jq -r '.labels | index("late") != null' <<<"$OUT")" "raced:1:true"
_rc label-add rc-1 dead >/dev/null
CD="$(ls -d "$XDG_CACHE_HOME"/baton/tracker/*_rc_.beads)"
mkdir "$CD/.get,rc-1.lock"; ( exit 0 ) & DEAD=$!; wait "$DEAD"; echo "$DEAD" >"$CD/.get,rc-1.lock/pid"
S0="$SECONDS"; OUT="$(BATON_TRACKER_CACHE_WAIT=30 _rc get rc-1)"
_eq "a dead reader's lock is taken over"               "$([ $((SECONDS - S0)) -lt 5 ] && echo fast || echo slow):$(jq -r '.labels | index("dead") != null' <<<"$OUT")" "fast:true"

# =============================================================================================
echo
printf 'tracker seam: %d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
