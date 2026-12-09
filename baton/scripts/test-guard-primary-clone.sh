#!/usr/bin/env bash
# baton — tests for the primary-clone guard: no branch is created in a member repo's primary clone,
# and nothing else is affected. Runs as every agent (hook-under-test.sh).
#
# Hermetic: throwaway repos and a workspace under a temp dir. Needs git, yq and jq. Exit 0 = all
# passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=SCRIPTDIR/hook-under-test.sh
. "$HERE/hook-under-test.sh"

TMP="$(mktemp -d)" || { echo "mktemp -d failed" >&2; exit 2; }
[ -n "$TMP" ] && [ -d "$TMP" ] || { echo "mktemp -d gave no directory" >&2; exit 2; }
TMP="$(cd "$TMP" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0

unset BATON_CONTEXT CLAUDE_PROJECT_DIR
export HOME="$TMP" BATON_WORKSPACES="$TMP/ws"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com
export GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com

mkdir -p "$TMP/code" "$TMP/plain"
for r in ws code/app code/lib-x code/other; do
  git init -q "$TMP/$r" && git -C "$TMP/$r" commit -q --allow-empty -m x
done
git -C "$TMP/code/app" worktree add -q "$TMP/code/app-worktrees/w" -b w
mkdir "$TMP/code/app/sub"
cat >"$TMP/ws/context.yaml" <<YAML
name: one
default: true
code_root: ~/code
task_tracking:
  type: beads
  dir: $TMP/tracker
member_repos:
  - ~/code/app
  - $TMP/code/lib-*
YAML

CWD="$TMP/code/app"; OUT=""
_run() { # $1 = command; sets RC and OUT
  OUT="$(_payload "$1" "$CWD" | _hook primary 2>&1)"; RC=$?
}
_check() { # $1 = what, $2 = wanted rc, $3 = command
  _run "$3"
  if [ "$RC" = "$2" ] && if [ "$2" = 2 ]; then [ -n "$OUT" ]; else [ -z "$OUT" ]; fi; then PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"
  else FAIL=$((FAIL+1)); printf '  ❌ %s\n     rc %s, want %s: %s\n' "$1" "$RC" "$2" "$OUT"; fi
}
_blocks() { _check "$1" 2 "$2"; }
_allows() { _check "$1" 0 "$2"; }

echo "creating a branch in a member's primary clone"
_blocks "checkout -b"            "git checkout -b x"
_blocks "checkout -B"            "git checkout -B x"
_blocks "switch -c"              "git switch -c x"
_blocks "switch --create"        "git switch --create x"
_blocks "branch <name>"          "git branch x"
_blocks "a subdirectory"         "cd sub; git checkout -b x"
_blocks "after another command"  "git fetch && git checkout -b x"
_blocks "a member by glob"       "git -C $TMP/code/lib-x checkout -b x"
_blocks "git -C, quoted"         "git -C \"$TMP/code/app\" switch -c x"
_blocks "git -C with ~"          "git -C ~/code/app checkout -b x"
_blocks "checkout --track"       "git checkout --track origin/x"
_blocks "a name in a variable"   'git branch "$NEW_BRANCH"'
_blocks "over a line break"      $'git checkout \\\n  -b x'
_blocks "inside backticks"       'echo `git checkout -b x`'
_blocks "inside \$( )"           'echo "$(git switch -c x)"'
_blocks "after git worktree"     "git worktree list; git checkout -b x"
# The parser can't follow these, so the raw text decides: fail closed.
_blocks "eval"                   "eval 'git checkout -b x'"
_blocks "bash -c"                "bash -c 'git branch x'"
_blocks "eval next to prose"     "eval true; echo 'git checkout -b x'"
CWD="$TMP/plain"
_blocks "git -C from elsewhere"  "git -C $TMP/code/app branch x"
CWD="$TMP/code/app"
_run "git checkout -b x"
START="baton:start"; [ "$HOOK_IMPL" = kiro ] && START="baton-start"   # the skill as this agent installs it
for want in "primary clone of 'app' (context: one)" "$TMP/code/app" \
            "worktree add \"~/code/app-worktrees/<branch>\" -b <branch> origin/main" "or run $START,"; do
  case "$OUT" in *"$want"*) PASS=$((PASS+1)); echo "  ✅ the message names $want" ;;
    *) FAIL=$((FAIL+1)); echo "  ❌ the message names $want"; echo "     $OUT" ;; esac
done

echo "everything else"
_allows "worktree add -b"        "git worktree add ../w2 -b w2 origin/main"
_allows "checking out main"      "git checkout main"
_allows "switch to a branch"     "git switch main"
_allows "listing branches"       "git branch -a && git branch --show-current"
_allows "deleting a branch"      "git branch -d old"
_allows "a pipe after git"       "git log | grep branch x"
_allows "prose"                  "echo checkout switch branch"
_allows "prose in an argument"   "bd create -d 'run git checkout -b x, then git branch y'"
_allows "prose in a heredoc"     "$(cat <<'CMD'
cat > /dev/null <<'EOF'
The carrier is read with `git rev-parse --git-dir`; never `git checkout -b x` in the primary.
git switch -c y && git branch z
EOF
bd create --title t --body-file /dev/null
CMD
)"
_allows "a commit message"       'git commit --allow-empty -m "git switch -c x"'
_allows "deleting, -D"           'git branch -D "$OLD_BRANCH"'
_allows "deleting, git -C"       "git -C $TMP/code/app branch --delete old"
_allows "renaming"               "git branch -m old new"
_allows "a linked worktree"      "git -C $TMP/code/app-worktrees/w checkout -b y"
_allows "not a member"           "git -C $TMP/code/other checkout -b x"
_allows "the workspace"          "git -C $TMP/ws checkout -b x"
_allows "not a repository"       "git -C $TMP/plain checkout -b x"
_allows "a missing directory"    "git -C $TMP/none checkout -b x"
CWD=""
_allows "no cwd"                 "git checkout -b x"
CWD="$TMP/code/app"

echo "inputs that must not break a call"
for p in "" "not json checkout -b" '{"tool_name":"Write","cwd":"'"$TMP/code/app"'","tool_input":{"command":"git checkout -b x"}}'; do
  _hook primary <<<"$p" >/dev/null 2>&1; RC=$?
  if [ "$RC" = 0 ]; then PASS=$((PASS+1)); echo "  ✅ payload '$p'"; else FAIL=$((FAIL+1)); echo "  ❌ payload '$p': rc $RC"; fi
done
unset BATON_WORKSPACES
_allows "no registry at all"     "git checkout -b x"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
