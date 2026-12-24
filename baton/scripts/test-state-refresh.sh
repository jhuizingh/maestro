#!/usr/bin/env bash
# baton — tests for scripts/state.sh refresh, and the `baton-hook state refresh` it writes through.
#
# Hermetic: the tracker is a read-only file-backed fake backend (`memo`) that fails any write verb,
# the forge a fake backend (`fake`) answering from files; both log their calls. The state
# directory is under a temp XDG_STATE_HOME. The binary is $BATON_HOOK_BIN, else built with cargo
# from this checkout. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }
if [ -z "${BATON_HOOK_BIN:-}" ]; then
  cargo build -q --manifest-path "$ROOT/Cargo.toml" -p baton-hook || { echo "cargo build failed" >&2; exit 2; }
  BATON_HOOK_BIN="$ROOT/target/debug/baton-hook"
fi
[ -x "$BATON_HOOK_BIN" ] || { echo "not executable: $BATON_HOOK_BIN" >&2; exit 2; }
export BATON_HOOK_BIN

TMP="$(mktemp -d)"; TMP="$(cd -P "$TMP" && pwd)"
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }

unset CLAUDE_CODE_REMOTE BATON_TRACKER_RELAY BATON_RELAY_SESSION BEADS_DIR BATON_STATE_REFRESH BATON_CONTEXT
export XDG_STATE_HOME="$TMP/state"
# The stub tracker below is edited around the seam between refreshes, which the read cache (rightly)
# does not see for its TTL. Not what these tests are about; tracker.sh's own tests cover the cache.
export XDG_CACHE_HOME="$TMP/cache" BATON_TRACKER_CACHE=off

# A plugin tree: scripts/, hooks/run, and the plugin.json baton-hook reads its version from.
P="$TMP/baton"; S="$P/scripts"; mkdir -p "$S/tracker" "$S/forge" "$P/hooks" "$P/.claude-plugin"
cp "$HERE/state.sh" "$HERE/lib-lock.sh" "$HERE/pr-review.sh" "$HERE/tracker.sh" "$HERE/tracker-relay.sh" "$HERE/forge.sh" "$S/"
cp "$HERE"/tracker/lib-*.sh "$S/tracker/"
cp "$HERE/../hooks/run" "$P/hooks/"
cp "$HERE/../.claude-plugin/plugin.json" "$P/.claude-plugin/"

cat >"$S/tracker/memo.sh" <<'EOF2'
#!/usr/bin/env bash
set -uo pipefail
D="${BATON_TRACKER_DIR:?}"
printf '%s\n' "$*" >>"$D/calls"
verb="$1"; shift
grep -qx -- "$verb" "$D/fail" 2>/dev/null && exit 1
grep -qx -- "$verb" "$D/unsupported" 2>/dev/null && exit 4
case "$verb" in
  list) [ "$*" = "--status active" ] || exit 1; jq -c 'map(select(.status != "closed"))' "$D/tasks.json" ;;
  get)  jq -ce --arg id "$1" '[.[] | select(.id == $id)][0] // empty' "$D/tasks.json" || exit 3 ;;
  whoami) [ -f "$D/whoami" ] || exit 4; cat "$D/whoami" ;;
  decisions) [ "${2:-}" = --all ] || exit 1; cat "$D/$1.decisions" 2>/dev/null || echo '[]' ;;
  list-branches) cat "$D/$1.registry" 2>/dev/null || echo '[]' ;;
  # Native get-many only when $D/batch exists; otherwise exit 4, and tracker.sh composes it from
  # get, decisions and list-branches.
  get-many)
    [ -f "$D/batch" ] || exit 4
    [ "${1:-}" = --with ] && shift 2
    for id in "$@"; do
      jq -ce --arg id "$id" '[.[] | select(.id == $id)][0] // empty' "$D/tasks.json" >/dev/null || continue
      jq -cn --arg id "$id" --slurpfile t "$D/tasks.json" \
        --argjson d "$(cat "$D/$id.decisions" 2>/dev/null || echo '[]')" \
        --argjson b "$(cat "$D/$id.registry" 2>/dev/null || echo '[]')" \
        '{id: $id, task: ([$t[0][] | select(.id == $id)][0]), decisions: $d, branches: $b}'
    done | jq -cs . ;;
  *) echo "memo: write verb $verb" >&2; exit 1 ;;
esac
EOF2
# `fake` forge: change-get <selector> answers from changes/<selector with / as _>.json, exit 3
# without one; `down` makes every call exit 5.
cat >"$S/forge/fake.sh" <<EOF2
#!/usr/bin/env bash
F="$TMP/forge"
printf '%s\n' "\$*" >>"\$F/calls"
[ -f "\$F/down" ] && exit 5
case "\$1" in
  change-get) f="\$F/changes/\$(printf '%s' "\$2" | tr '/:' '__').json"; [ -f "\$f" ] || exit 3; cat "\$f" ;;
  change-reviews) f="\$F/reviews/\$(printf '%s' "\$2" | tr '/:' '__').json"; [ -f "\$f" ] || exit 3; cat "\$f" ;;
  whoami) [ -f "\$F/login" ] || exit 4; jq -cn --arg l "\$(cat "\$F/login")" '{login: \$l}' ;;
  repo-resolve) shift; while [ \$# -gt 0 ]; do case "\$1" in --owner) o="\$2";; --name) n="\$2";; esac; shift 2; done
                jq -cn --arg r "\$o/\$n" '{repo: \$r}' ;;
  *) exit 4 ;;
esac
EOF2
chmod +x "$S/tracker/memo.sh" "$S/forge/fake.sh"

DB="$TMP/tracker"; mkdir -p "$DB" "$TMP/forge/changes" "$TMP/forge/reviews"
CTXF="$TMP/ctx.json"
jq -n --arg d "$DB" '{name: "t", task_tracking: {type: "memo", dir: $d},
  integration: {forge: "fake"}, github: {owner: "acme"}}' >"$CTXF"
SD="$XDG_STATE_HOME/baton/contexts/t"
REFRESH() { "$S/state.sh" --context "$CTXF" refresh "$@"; }
change() { # change <file key> <number> <state> [<checks state>]
  jq -n --argjson n "$2" --arg s "$3" --arg c "${4:-passing}" '{forge: "github", repo: "acme/widgets",
    number: $n, url: "https://example.test/acme/widgets/pull/\($n)", state: $s, draft: false,
    merged_at: null, mergeable: "yes", checks: {state: $c, failing: [], pending: [], runs: []},
    review_decision: "none", review_requests: [], head_sha: "abc"}' >"$TMP/forge/changes/$1.json"
}

jq -n '[
  {id: "t-1", title: "Mine", status: "in_progress", assignee: "Sam", labels: []},
  {id: "t-2", title: "Theirs", status: "open", assignee: "pat", labels: [], state: {state: "paused", by: "pat"}},
  {id: "t-3", title: "Asks", status: "open", labels: ["needs-decision"]},
  {id: "t-4", title: "Backlog", status: "open", labels: []},
  {id: "t-5", title: "Done", status: "closed", labels: []}
]' >"$DB/tasks.json"
echo '{"user":"Sam","source":"git user.name"}' >"$DB/whoami"
echo '[{"id":"d1","question":"Which?","options":["a","b"],"recommendation":"1","status":"open"}]' >"$DB/t-3.decisions"
echo '[{"repo":"widgets","branch":"t-1-x","worktree":"/nowhere","status":"pr-open","pr":"7","created":"2026-12-01T00:00:00Z"}]' >"$DB/t-1.registry"
echo '[{"repo":"widgets","branch":"t-2-x","worktree":"","status":"pr-open","pr":"8","pr_url":"https://example.test/acme/widgets/pull/8"}]' >"$DB/t-2.registry"
change 7 7 open failing
change https___example.test_acme_widgets_pull_8 8 open

echo "== a full refresh"
OUT="$(REFRESH)"; RC=$?
_eq "exit 0" "$RC" 0
_eq "result" "$(jq -r .result <<<"$OUT")" refreshed
_eq "active list" "$(jq -c .tasks.active "$SD/context.json")" '["t-1","t-2","t-3"]'
_eq "counts" "$(jq -c '.tasks.counts | [.active, .backlog, .hidden, .state_unknown]' "$SD/context.json")" '[3,1,1,1]'
_eq "whoami" "$(jq -r .whoami.user "$SD/context.json")" Sam
_eq "tracker part" "$(jq -r .tracker.title "$SD/tasks/t-1.json")" Mine
_eq "decisions part" "$(jq -r '.decisions.items[0].id' "$SD/tasks/t-3.json")" d1
_eq "change by pr number, through repo-resolve (no worktree on disk)" \
  "$(jq -r '.branches.items[0].change | "\(.number) \(.checks.state)"' "$SD/tasks/t-1.json")" "7 failing"
_has "the forge was asked for checks and reviews" "$(cat "$TMP/forge/calls")" "change-get 7 --repo acme/widgets --with checks,reviews"
_eq "change by pr_url" "$(jq -r '.branches.items[0].change.number' "$SD/tasks/t-2.json")" 8
_eq "backlog and closed tasks have no file" "$(ls "$SD/tasks")" "$(printf 't-1.json\nt-2.json\nt-3.json')"
_eq "the tracker was only read" "$(grep -cvE '^(list|get|get-many|whoami|decisions|list-branches)( |$)' "$DB/calls")" 0

echo "== other machines' writes arrive"
jq '(.[] | select(.id == "t-1")) |= (.status = "closed") | (.[] | select(.id == "t-4")) |= (.status = "in_progress")' \
  "$DB/tasks.json" >"$DB/x" && mv "$DB/x" "$DB/tasks.json"
change 7 7 merged
OUT="$(REFRESH)"
_eq "the closed task left the active list, the started one joined" "$(jq -c .tasks.active "$SD/context.json")" '["t-2","t-3","t-4"]'
_eq "its file is gone (no local work)" "$([ -e "$SD/tasks/t-1.json" ] && echo yes || echo no)" no
_has "and was reported dropped" "$(jq -c .dropped <<<"$OUT")" "t-1.json"

echo "== local work keeps a closed task's file, up to date"
"$BATON_HOOK_BIN" state write --context t --leaf t-1 --worktree /wt/t-1 --branch t-1-x >/dev/null
REFRESH >/dev/null
_eq "kept" "$(jq -r .tracker.status "$SD/tasks/t-1.json")" closed
_eq "its merged change observed" "$(jq -r '.branches.items[0].change.state' "$SD/tasks/t-1.json")" merged
_eq "but it is not active" "$(jq -c .tasks.active "$SD/context.json")" '["t-2","t-3","t-4"]'

echo "== failed reads keep what was there"
touch "$TMP/forge/down"; echo list-branches >"$DB/fail"; echo whoami >>"$DB/fail"
REFRESH >/dev/null; RC=$?
_eq "still exit 0" "$RC" 0
_eq "the change kept" "$(jq -r '.branches.items[0].change.number' "$SD/tasks/t-2.json")" 8
_eq "whoami kept" "$(jq -r .whoami.user "$SD/context.json")" Sam
rm -f "$TMP/forge/down" "$DB/fail"
echo whoami >"$DB/unsupported"; REFRESH >/dev/null; rm -f "$DB/unsupported"
_eq "a tracker that cannot say who you are: user null" "$(jq -r .whoami.user "$SD/context.json")" null
_eq "and nothing is hidden" "$(jq -r .tasks.counts.hidden "$SD/context.json")" 0
echo list >"$DB/fail"
OUT="$(REFRESH 2>&1)"; RC=$?
_eq "an unreadable task list: exit 1" "$RC" 1
_has "says nothing was written" "$OUT" "nothing was written"
_eq "the files are as they were" "$(jq -c .tasks.active "$SD/context.json")" '["t-2","t-3","t-4"]'
rm -f "$DB/fail"

echo "== one task"
echo '[{"id":"d2","question":"Now?","options":[],"status":"open"}]' >"$DB/t-2.decisions"
BEFORE="$(cat "$SD/context.json")"
OUT="$(REFRESH --task t-2)"; RC=$?
_eq "exit 0" "$RC" 0
_eq "its decisions refreshed" "$(jq -r '.decisions.items[0].id' "$SD/tasks/t-2.json")" d2
_eq "context.json untouched" "$(cat "$SD/context.json")" "$BEFORE"
OUT="$(REFRESH --task t-99 2>&1)"; RC=$?
_eq "an unknown task: exit 1" "$RC" 1
REFRESH --task t-5 >/dev/null
_eq "a closed task with no file gets none" "$([ -e "$SD/tasks/t-5.json" ] && echo yes || echo no)" no

echo "== --no-forge, --if-older, single flight"
: >"$TMP/forge/calls"
REFRESH --no-forge >/dev/null
_eq "--no-forge asks the forge nothing" "$(wc -l <"$TMP/forge/calls" | tr -d ' ')" 0
: >"$DB/calls"
OUT="$(REFRESH --if-older 3600)"
_eq "fresh: nothing done" "$(jq -r .result <<<"$OUT")" fresh
_eq "and nothing read" "$(wc -l <"$DB/calls" | tr -d ' ')" 0
OUT="$(REFRESH --task t-2 --if-older 3600)"
_eq "fresh, one task" "$(jq -r .result <<<"$OUT")" fresh
_eq "stale: refreshed" "$(REFRESH --if-older 0 | jq -r .result)" refreshed
mkdir "$SD/.refresh.running"; sleep 30 & SLEEPER=$!; echo "$SLEEPER" >"$SD/.refresh.running/pid"
_eq "one already running: a no-op" "$(REFRESH | jq -r .result)" running
kill "$SLEEPER" 2>/dev/null; wait "$SLEEPER" 2>/dev/null
_eq "a dead runner's lock is taken over" "$(REFRESH | jq -r .result)" refreshed
_eq "and released" "$([ -e "$SD/.refresh.running" ] && echo yes || echo no)" no

echo "== background"
rm -f "$SD/context.json"
OUT="$(REFRESH --background)"
_eq "returns at once" "$(jq -r .result <<<"$OUT")" started
for _ in $(seq 1 50); do [ -s "$SD/context.json" ] && break; sleep 0.2; done
_eq "the detached run wrote the summary" "$(jq -c .tasks.active "$SD/context.json" 2>/dev/null)" '["t-2","t-3","t-4"]'
for _ in $(seq 1 25); do ls "$SD"/.refresh.ctx.* >/dev/null 2>&1 || break; sleep 0.2; done
_eq "its context copy is cleaned up" "$(ls "$SD"/.refresh.ctx.* 2>/dev/null | wc -l | tr -d ' ')" 0

echo "== the context by name"
mkdir -p "$TMP/ws"; jq -r '"name: t\ntask_tracking:\n  type: memo\n  dir: \(.task_tracking.dir)\nintegration:\n  forge: fake\n"' "$CTXF" >"$TMP/ws/context.yaml"
cp "$HERE/resolve-context.sh" "$S/"
if command -v yq >/dev/null 2>&1; then
  OUT="$(cd "$TMP" && BATON_WORKSPACES="$TMP/ws" "$S/state.sh" refresh --context t --no-forge)"; RC=$?
  _eq "refresh --context <name>" "$RC/$(jq -r .result <<<"$OUT")" "0/refreshed"
  OUT="$(cd "$TMP" && BATON_WORKSPACES="$TMP/ws" "$S/state.sh" refresh --context nope 2>&1)"; RC=$?
  _eq "an unknown name: exit 1" "$RC" 1
else
  echo "  (yq not installed: --context <name> not tested)"
fi

echo "== check runs and a review task's verdict"
RPR="https://example.test/acme/widgets/pull/9"
jq --arg pr "$RPR" '. + [{id: "t-6", title: "Review it", status: "in_progress", labels: ["pr-review"], state: {state: "paused", by: "Sam"},
          description: "Review of \($pr)"}]' "$DB/tasks.json" >"$DB/x" && mv "$DB/x" "$DB/tasks.json"
jq '.checks.runs = [{name: "test", state: "failing", url: "https://ci.test/1"}] | .checks.state = "failing"' \
  "$TMP/forge/changes/https___example.test_acme_widgets_pull_8.json" >"$TMP/x" \
  && mv "$TMP/x" "$TMP/forge/changes/https___example.test_acme_widgets_pull_8.json"
echo '{"state":"open","review_requests":["sam"],"latest_reviews":[]}' >"$TMP/forge/changes/https___example.test_acme_widgets_pull_9.json"
REFRESH >/dev/null
_eq "check runs are kept" "$(jq -c '.branches.items[0].change.checks.runs' "$SD/tasks/t-2.json")" \
  '[{"name":"test","state":"failing","url":"https://ci.test/1"}]'
_eq "a pr-review task has its verdict" "$(jq -c '.review | [.pending, .why, (.observed_at | type)]' "$SD/tasks/t-6.json")" \
  '["yes","no review submitted yet","string"]'
_eq "another task has none" "$(jq -c '.review // "none"' "$SD/tasks/t-2.json")" '"none"'
# The verdict moves with the PR; --no-forge and a failed read leave it be.
echo '{"state":"merged","review_requests":[],"latest_reviews":[]}' >"$TMP/forge/changes/https___example.test_acme_widgets_pull_9.json"
: >"$TMP/forge/calls"
REFRESH --no-forge >/dev/null
_eq "--no-forge keeps the verdict" "$(jq -r .review.pending "$SD/tasks/t-6.json")/$(wc -l <"$TMP/forge/calls" | tr -d ' ')" "yes/0"
touch "$TMP/forge/down"; REFRESH --task t-6 >/dev/null; rm -f "$TMP/forge/down"
_eq "an unreadable PR makes it unknown, not missing" "$(jq -r .review.pending "$SD/tasks/t-6.json")" unknown
rm -f "$TMP/forge/changes/https___example.test_acme_widgets_pull_9.json"
echo '{"state":"merged","review_requests":[],"latest_reviews":[]}' >"$TMP/forge/changes/https___example.test_acme_widgets_pull_9.json"
REFRESH --task t-6 >/dev/null
_eq "--task rewrites it from the PR" "$(jq -c '[.review.pending, .review.why]' "$SD/tasks/t-6.json")" '["no","PR merged"]'

echo "== a review waiting on its author"
K=https___example.test_acme_widgets_pull_9
echo sam >"$TMP/forge/login"
jq -n '{state: "open", author: "pat", head: {sha: "h1"}, review_requests: [],
        latest_reviews: [{login: "sam", state: "changes_requested"}]}' >"$TMP/forge/changes/$K.json"
echo '[{"login":"sam","state":"changes_requested","commit_id":"h1"}]' >"$TMP/forge/reviews/$K.json"
jq '(.[] | select(.id == "t-6") | .state) = null' "$DB/tasks.json" >"$DB/x" && mv "$DB/x" "$DB/tasks.json"
REFRESH --task t-6 >/dev/null
_eq "the review's facts are kept" "$(jq -c '.review | [.pending, .state, .pushed_since, .author]' "$SD/tasks/t-6.json")" \
  '["no","CHANGES_REQUESTED","no","pat"]'
_eq "nothing declared: the ball is the author's" "$(jq -c '.workflow | [.phase, .ball, .who]' "$SD/tasks/t-6.json")" \
  '["reviewed","author",["pat"]]'
jq '(.[] | select(.id == "t-6") | .state) = {state: "blocked", on: "pat: the must-fix", by: "Sam"}' "$DB/tasks.json" >"$DB/x" \
  && mv "$DB/x" "$DB/tasks.json"
REFRESH --task t-6 >/dev/null
_eq "declared blocked: blocked on its on" "$(jq -c '.workflow | [.ball, .who, .flags]' "$SD/tasks/t-6.json")" \
  '["external",["pat: the must-fix"],[]]'
jq '.head.sha = "h2"' "$TMP/forge/changes/$K.json" >"$TMP/x" && mv "$TMP/x" "$TMP/forge/changes/$K.json"
REFRESH --task t-6 >/dev/null
_eq "the author pushed: waiting on you again" "$(jq -c '.review | [.pending, .why, .pushed_since]' "$SD/tasks/t-6.json")" \
  '["yes","pushed since your review (CHANGES_REQUESTED)","yes"]'
_eq "…over the declaration, which is stale" "$(jq -c '.workflow | [.phase, .ball, .flags]' "$SD/tasks/t-6.json")" \
  '["reviewing","me",["declared-stale"]]'
rm -f "$TMP/forge/reviews/$K.json"
REFRESH --task t-6 >/dev/null
_eq "the reviews unreadable: whether it was pushed is unknown" "$(jq -r '.review.pushed_since' "$SD/tasks/t-6.json")" unknown
rm -f "$TMP/forge/login"

echo "== ancestry: the local tree and the inherited external ref (jbh-py07)"
# t-90 (closed, so not in the list) > t-91 (open epic, in the list) > t-92 (active) > t-93 (active)
jq '. + [
  {id: "t-90", title: "Root stream", type: "epic", status: "closed", labels: [], parent: null},
  {id: "t-91", title: "Billing", type: "epic", status: "open", labels: [], parent: "t-90", external_ref: "jira-ABC-100"},
  {id: "t-92", title: "Retry exports", status: "in_progress", labels: [], parent: "t-91", external_ref: "jira-ABC-110"},
  {id: "t-93", title: "Retry queue", status: "in_progress", labels: [], parent: "t-92", external_ref: ""},
  {id: "t-94", title: "Loop a", status: "in_progress", labels: [], parent: "t-95"},
  {id: "t-95", title: "Loop b", status: "open", labels: [], parent: "t-94"},
  {id: "t-96", title: "Orphan", status: "in_progress", labels: [], parent: "t-gone"}
]' "$DB/tasks.json" >"$DB/x" && mv "$DB/x" "$DB/tasks.json"
: >"$DB/calls"
REFRESH >/dev/null
_eq "ancestors, nearest first, through a closed one the list lacks" \
  "$(jq -c '[.tracker.ancestors[] | [.id, .title, .status]]' "$SD/tasks/t-93.json")" \
  '[["t-92","Retry exports","in_progress"],["t-91","Billing","open"],["t-90","Root stream","closed"]]'
_eq "…the closed one read with one get" "$(grep -c '^get t-90$' "$DB/calls")" 1
_eq "an empty external_ref inherits the nearest ancestor's" \
  "$(jq -c '[.tracker.external_ref, .tracker.remote]' "$SD/tasks/t-93.json")" '[null,{"ref":"jira-ABC-110","from":"t-92"}]'
_eq "its own external_ref is its remote" "$(jq -c .tracker.remote "$SD/tasks/t-92.json")" '{"ref":"jira-ABC-110","from":null}'
_eq "a top-level task has no ancestors and no remote" "$(jq -c '[.tracker.ancestors, .tracker.remote]' "$SD/tasks/t-1.json" 2>/dev/null || jq -c '[.tracker.ancestors, .tracker.remote]' "$SD/tasks/t-4.json")" '[[],null]'
_eq "a loop stops and says so" "$(jq -c '[[.tracker.ancestors[].id], .tracker.ancestors_truncated]' "$SD/tasks/t-94.json")" '[["t-95"],true]'
_eq "an unreadable parent ends the walk with its id alone" "$(jq -c '.tracker.ancestors' "$SD/tasks/t-96.json")" \
  '[{"id":"t-gone","title":null,"type":null,"status":null,"external_ref":null}]'
_eq "the backlog's parents are not read" "$(grep -c '^get t-gone$' "$DB/calls")" 1
: >"$DB/calls"
REFRESH --task t-93 >/dev/null
_eq "--task walks the chain with a get per level" \
  "$(jq -c '[.tracker.ancestors[].id]' "$SD/tasks/t-93.json")/$(grep -c '^get t-9[012]$' "$DB/calls")" '["t-92","t-91","t-90"]/3'
"$BATON_HOOK_BIN" state write --context t --leaf t-93 --step resume \
  --tracker "$(jq -c '.[] | select(.id == "t-93")' "$DB/tasks.json")" >/dev/null
_eq "a skill's tracker write keeps the walk while the parent is the same" \
  "$(jq -c '[[.tracker.ancestors[].id], .tracker.remote.ref]' "$SD/tasks/t-93.json")" '[["t-92","t-91","t-90"],"jira-ABC-110"]'
"$BATON_HOOK_BIN" state write --context t --leaf t-93 --step resume \
  --tracker "$(jq -c '.[] | select(.id == "t-93") | .parent = "t-91"' "$DB/tasks.json")" >/dev/null
_eq "…and drops it when the parent changed, until the next refresh" "$(jq -c '.tracker.ancestors' "$SD/tasks/t-93.json")" '[]'

echo "== one batched read (get-many, jbh-3pif)"
# The same refresh with the backend answering get-many itself must write the same files, and read
# every fetched task in one call rather than three per task.
_snap() { for f in "$SD"/tasks/*.json; do printf '%s ' "$(basename "$f")"
  jq -cS 'walk(if type == "object" then del(.observed_at, .updated_at) else . end)' "$f"; done; }
REFRESH >/dev/null; COMPOSED="$(_snap)"
touch "$DB/batch"; : >"$DB/calls"
REFRESH >/dev/null
_eq "the same files as the composed reads" "$(_snap)" "$COMPOSED"
_eq "one get-many with decisions and branches" "$(grep -c '^get-many --with decisions,branches ' "$DB/calls")" 1
_eq "no per-task reads" "$(grep -cE '^(get|decisions|list-branches) ' "$DB/calls")" 0
_eq "tracker calls: list, whoami, get-many, and one per ancestor generation" \
  "$(grep -c . "$DB/calls")" "$((3 + $(grep -c '^get-many [^-]' "$DB/calls")))"
: >"$DB/calls"; REFRESH --task t-2 >/dev/null
_eq "--task: one read" "$(cat "$DB/calls" | grep -v '^get-many t-' )" "get-many --with decisions,branches t-2"
echo get-many >"$DB/fail"
OUT="$(REFRESH 2>/dev/null)"; RC=$?
_eq "a failed get-many still refreshes" "$RC/$(jq -r .result <<<"$OUT")" "0/refreshed"
_eq "…and the decisions keep what they had" "$(jq -r '.decisions.items[0].id' "$SD/tasks/t-3.json")" d1
rm -f "$DB/fail" "$DB/batch"

echo "== skipped"
_eq "BATON_STATE_REFRESH=off" "$(BATON_STATE_REFRESH=off REFRESH | jq -r .result)" skipped
_eq "no binary: reads nothing" \
  "$(: >"$DB/calls"; BATON_HOOK_BIN="$TMP/none" HOME="$TMP" PATH=/usr/bin:/bin REFRESH | jq -r .result)/$(wc -l <"$DB/calls" | tr -d ' ')" "skipped/0"
OUT="$("$S/state.sh" --context "$CTXF" bogus 2>&1)"; RC=$?
_eq "an unknown verb: exit 1" "$RC" 1
OUT="$(REFRESH --if-older soon 2>&1)"; RC=$?
_eq "a bad --if-older: exit 1" "$RC" 1

echo
echo "passed: $PASS  failed: $FAIL"
[ "$FAIL" -eq 0 ]
