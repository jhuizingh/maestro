#!/usr/bin/env bash
# baton — tests for scripts/rename-branch.sh: renaming a task worktree's branch keeps git, the
# identity carrier and the branch registry in step, and refuses — changing nothing — when it can't.
#
# Hermetic: the tracker is a fake backend (`memo`) that stores comments in a file and sources the
# REAL lib-registry.sh, so the fold under test is the shipped one. `gh` is a fake on PATH that
# answers `pr view` from per-branch fixtures. Nothing touches a real tracker, GitHub or the
# network. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo "git is required" >&2; exit 2; }

TMP="$(mktemp -d)"
export BATON_STATE_WRITE_THROUGH=off  # tracker.sh's state write-through is test-tracker.sh's to test
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0

_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }

unset CLAUDE_CODE_REMOTE BATON_TRACKER_RELAY BATON_RELAY_SESSION BEADS_DIR GH_HOST CLAUDE_PLUGIN_ROOT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

S="$TMP/scripts"; mkdir -p "$S/tracker" "$S/forge"
cp "$HERE/tracker.sh" "$HERE/tracker-relay.sh" "$HERE/tracker-sync.sh" "$HERE/task-identity.sh" \
   "$HERE/merge-state.sh" "$HERE/rename-branch.sh" "$HERE/forge.sh" "$S/"
cp "$HERE/tracker/lib-registry.sh" "$S/tracker/"
cp "$HERE/forge/github.sh" "$S/forge/"

# `memo`: tasks are files; comments are a JSON array per task. The registry verbs are the real
# lib-registry.sh, exactly as the beads backend uses it.
cat >"$S/tracker/memo.sh" <<'EOF'
#!/usr/bin/env bash
set -uo pipefail
D="${BATON_TRACKER_DIR:?}"; mkdir -p "$D/tasks" "$D/comments"
_reg_comments_json() { cat "$D/comments/$1.json" 2>/dev/null || echo '[]'; }
_reg_comment_add() {
  local f="$D/comments/$1.json"
  jq -c --arg t "$2" --arg at "$(date -u +%Y-%m-%dT%H:%M:%S.%NZ 2>/dev/null)" --argjson n "$(_reg_comments_json "$1" | jq length)" \
    '. + [{text:$t, created_at:("2026-06-01T00:00:" + (if $n < 10 then "0" else "" end) + ($n|tostring) + "Z")}]' \
    <<<"$(_reg_comments_json "$1")" >"$f.t" && mv "$f.t" "$f"
}
. "$BATON_TRACKER_LIB/lib-registry.sh"
verb="$1"; shift
case "$verb" in
  get) [ -f "$D/tasks/${1:-}.json" ] || exit 3; cat "$D/tasks/$1.json" ;;
  record-branch)
    id="$1"; shift; a=()
    while [ $# -gt 0 ]; do a+=("${1#--}=$2"); shift 2; done
    _reg_append --new "$id" "${a[@]}" ;;
  list-branches) _reg_list "$1" ;;
  update-branch) id="$1"; br="$2"; shift 2; _reg_update "$id" "$br" "$@" ;;
  rename-branch)
    id="$1"; old="$2"; new="$3"; shift 3; repo=""
    [ "${1:-}" = --repo ] && repo="$2"
    _reg_rename "$id" "$old" "$new" "$repo" ;;
  remote) echo "pushed" >>"$D/pushes"; exit 4 ;;
  *) exit 4 ;;
esac
EOF

# `gh pr view <branch>`: from $GHD/<branch>.json, else "no pull requests found".
GHD="$TMP/gh"; mkdir -p "$TMP/bin" "$GHD"
cat >"$TMP/bin/gh" <<EOF
#!/usr/bin/env bash
if [ "\$1 \$2" = "pr view" ] && [ -f "$GHD/\$3.json" ]; then cat "$GHD/\$3.json"; exit 0; fi
echo "no pull requests found for branch \"\$3\"" >&2; exit 1
EOF
chmod +x "$TMP/bin/gh"
export PATH="$TMP/bin:$PATH"

TRKD="$TMP/trk"; mkdir -p "$TRKD/tasks"
CTX="$TMP/ctx.json"
jq -n --arg d "$TRKD" '{name:"t", _workspace:"/nonexistent", task_tracking:{type:"memo", dir:$d}}' >"$CTX"
_T() { "$S/tracker.sh" --context "$CTX" "$@"; }
_R() { "$S/rename-branch.sh" --context "$CTX" "$@"; }

REPO="$TMP/repo"; git init -q -b main "$REPO"; git -C "$REPO" commit -q --allow-empty -m init

# A task worktree the way baton:start leaves it: branch, carrier, registry entry.
_mkwt() { # $1 = leaf, $2 = slug
  local wt="$TMP/wts/$1-$2"
  echo "{\"id\":\"$1\",\"status\":\"in_progress\"}" >"$TRKD/tasks/$1.json"
  git -C "$REPO" worktree add -q "$wt" -b "$1-$2"
  "$S/task-identity.sh" --context "$CTX" --write-carrier "$wt" --leaf "$1" --slug "$2" --branch "$1-$2" >/dev/null
  _T record-branch "$1" --repo repo --branch "$1-$2" --worktree "$wt" --created 2026-06-01T00:00:00Z
  printf '%s' "$wt"
}
_carrier_br() { sed -n 's/^branch=//p' "$(git -C "$1" rev-parse --path-format=absolute --git-dir)/baton-identity"; }

echo "a rename keeps all three records in step"
WT="$(_mkwt t-1 first-name)"
OUT="$(_R --worktree "$WT" --no-push t-1-better-name)"; RC=$?
_eq "the rename succeeds"                    "$RC" "0"
_eq "git has the new name"                   "$(git -C "$WT" branch --show-current)" "t-1-better-name"
_eq "the carrier has the new name"           "$(_carrier_br "$WT")" "t-1-better-name"
_eq "the registry has ONE entry, renamed"    "$(_T list-branches t-1 | jq -r 'map(.branch) | join(",")')" "t-1-better-name"
_eq "…keeping its worktree"                  "$(_T list-branches t-1 | jq -r '.[0].worktree')" "$WT"
_eq "…and the old name as history"           "$(_T list-branches t-1 | jq -c '.[0].previous_branches')" '["t-1-first-name"]'
_eq "the report says what changed"           "$(jq -r '"\(.from)>\(.to) \(.carrier) \(.registry)"' <<<"$OUT")" "t-1-first-name>t-1-better-name updated updated"
_eq "the worktree still resolves to its task" \
    "$("$S/task-identity.sh" --context "$CTX" --worktree "$WT" | jq -r '"\(.leaf) \(.branch)"')" "t-1 t-1-better-name"
_eq "--no-push pushed nothing"               "$([ -f "$TRKD/pushes" ] && echo pushed || echo none)" "none"

# What the rename is FOR: baton:finish names the branch from git, and must land on the real entry.
_T update-branch t-1 "$(git -C "$WT" branch --show-current)" status=merged ready=yes
_eq "a later update by git's name lands on the renamed entry" \
    "$(_T list-branches t-1 | jq -r 'map("\(.branch):\(.status):\(.worktree)") | join(",")')" "t-1-better-name:merged:$WT"

echo
echo "a dry run changes nothing"
WT="$(_mkwt t-2 alpha)"
OUT="$(_R --worktree "$WT" --dry-run t-2-beta)"
_eq "it reports what would change"  "$(jq -r '"\(.carrier) \(.registry) \(.dry_run)"' <<<"$OUT")" "would-update would-update true"
_eq "git is untouched"              "$(git -C "$WT" branch --show-current)" "t-2-alpha"
_eq "the carrier is untouched"      "$(_carrier_br "$WT")" "t-2-alpha"
_eq "the registry is untouched"     "$(_T list-branches t-2 | jq -r '.[0].branch')" "t-2-alpha"

echo
echo "refusals change nothing"
_refused() { # $1 = what, $2 = wt, $3 = expected stderr fragment, rest = args
  local what="$1" wt="$2" frag="$3"; shift 3
  local before out rc
  before="$(git -C "$wt" branch --show-current) $(_carrier_br "$wt") $(_T list-branches t-2 | jq -c .)"
  out="$(_R --worktree "$wt" --no-push "$@" 2>&1)"; rc=$?
  _eq  "$what is refused" "$rc" "1"
  _has "…saying why"      "$out" "$frag"
  _eq  "…and changes nothing" \
       "$(git -C "$wt" branch --show-current) $(_carrier_br "$wt") $(_T list-branches t-2 | jq -c .)" "$before"
}
git -C "$REPO" branch t-2-exists
_refused "a name an existing local branch has" "$WT" "already exists" t-2-exists
_refused "an invalid branch name"              "$WT" "not a valid branch name" 'bad..name'
_refused "the name it already has"             "$WT" "already named" t-2-alpha
_T record-branch t-2 --repo repo --branch t-2-registered --worktree /elsewhere
_refused "a name the registry already has"     "$WT" "merge two histories" t-2-registered
echo '{"state":"OPEN","number":7,"baseRefName":"main"}' >"$GHD/t-2-alpha.json"
_refused "a branch with an open PR (gh)"       "$WT" "open PR (#7)" t-2-gamma
rm -f "$GHD/t-2-alpha.json"
_T update-branch t-2 t-2-alpha status=pr-open pr=8
_refused "a branch with an open PR (registry)" "$WT" "open PR" t-2-gamma

echo
echo "what there is no record of is left alone, not invented"
echo '{"id":"t-3","status":"in_progress"}' >"$TRKD/tasks/t-3.json"
WT3="$TMP/wts/t-3-loose"; git -C "$REPO" worktree add -q "$WT3" -b t-3-loose
"$S/task-identity.sh" --context "$CTX" --write-carrier "$WT3" --leaf t-3 --slug loose --branch t-3-loose >/dev/null
OUT="$(_R --worktree "$WT3" t-3-tight 2>"$TMP/err")"; RC=$?
_eq  "a branch with no registry entry still renames"  "$RC" "0"
_eq  "…in git and the carrier"   "$(git -C "$WT3" branch --show-current) $(_carrier_br "$WT3")" "t-3-tight t-3-tight"
_eq  "…writing no registry entry" "$(_T list-branches t-3 | jq -c .)" "[]"
_eq  "…and reports registry none" "$(jq -r .registry <<<"$OUT")" "none"
_has "…and says so"               "$(cat "$TMP/err")" "no entry for 't-3-loose'"

_eq "outside a baton worktree it refuses" \
    "$(_R --worktree "$REPO" --no-push x >/dev/null 2>&1; echo $?)" "1"

echo
echo "an upstream is unset, so the next push cannot go to the old remote branch"
git init -q --bare "$TMP/origin.git"
git -C "$REPO" remote add origin "$TMP/origin.git"
WT="$(_mkwt t-4 up)"
git -C "$WT" push -q -u origin t-4-up 2>/dev/null
OUT="$(_R --worktree "$WT" --no-push t-4-down 2>"$TMP/err")"
_eq  "the old upstream is reported"  "$(jq -r .old_upstream <<<"$OUT")" "origin/t-4-up"
_eq  "the renamed branch has no upstream" \
     "$(git -C "$WT" rev-parse --abbrev-ref t-4-down@{upstream} 2>/dev/null || echo none)" "none"
_has "…and the old remote branch is named, not deleted" "$(cat "$TMP/err")" "origin/t-4-up"
_eq  "…which still exists"           "$(git -C "$TMP/origin.git" branch --list t-4-up | tr -d ' ')" "t-4-up"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
