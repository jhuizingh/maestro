#!/usr/bin/env bash
# baton — rename a task worktree's branch, keeping git, the identity carrier and the branch
# registry in step.
#
#   rename-branch.sh [--worktree <path>] [--context <file>] [--dry-run] [--no-push] <new-branch>
#
# --context hands a pre-resolved context (JSON) to every helper; default: they resolve it.
#
# THE THREE RECORDS OF A BRANCH NAME. A task's branch is named in three places, and a plain
# `git branch -m` changes only the first:
#   1. git itself                        — what every skill reads as $BR
#   2. the identity carrier's `branch=`  — written by baton:start (scripts/task-identity.sh)
#   3. the tracker's branch registry     — the entry baton:pr, baton:finish and
#                                          baton:cleanup-worktrees read and write by branch name
# After a bare `git branch -m`, every later `update-branch <leaf> $BR …` names a branch the
# registry has never seen: baton:finish's `status=merged ready=yes` lands in an orphan group, and
# the real entry stays `open` under the old name forever. That is the gap this script closes.
#
# WHAT IT DOES, in this order, after checking everything it can first:
#   - `git branch -m <old> <new>` in the worktree;
#   - unsets the upstream if there was one, so the next push cannot quietly go to the OLD remote
#     branch (the old remote branch itself is left alone — deleting it is outward-facing);
#   - `task-identity.sh --set-carrier-branch` (skipped, with a note, if there is no carrier);
#   - `tracker.sh rename-branch <leaf> <old> <new>`, which appends a rename event: the registry
#     keeps the entry's whole history under the new name, and lists the old one in
#     `previous_branches` (skipped, with a note, if the old name has no registry entry);
#   - `tracker-sync.sh push`, unless --no-push.
#
# REFUSED, with nothing changed, when: the worktree is not a baton worktree, HEAD is detached, the
# new name is not a valid branch name or already exists locally, the registry already has an entry
# under the new name, or the branch has an OPEN PR. GitHub ties a PR to its head branch name;
# pushing the renamed branch makes a new remote branch and the PR stays on the old one, so the
# registry's `pr` would name a PR whose head is a different branch. Rename before the PR, or close
# it first.
#
# Output: one JSON object on stdout — {leaf, from, to, old_upstream, carrier, registry, dry_run}.
# `carrier` and `registry` are `updated` | `none` (nothing recorded to update) | `would-update`.
# Exit 0 on success, 1 on a refusal or a failure (the reason on stderr). If git was renamed but
# the registry write then failed, the message names the exact command to finish it with.
#
# Requires: git, jq. The forge (scripts/forge.sh; GitHub: gh) is optional: without it the open-PR
# check falls back to the registry alone.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
IDENT="$HERE/task-identity.sh"
TRK="$HERE/tracker.sh"
SYNC="$HERE/tracker-sync.sh"
MS="$HERE/merge-state.sh"

WT="$PWD"; NEW=""; DRY=no; PUSH=yes; CTXF=""

_die() { echo "rename-branch: $*" >&2; exit 1; }
_note() { echo "rename-branch: $*" >&2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --worktree) WT="${2:-}"; shift 2 || _die "option '$1' needs a value"; [ -n "$WT" ] || _die "--worktree needs a value" ;;
    --context)  CTXF="${2:-}"; shift 2 || _die "option '$1' needs a value"; [ -r "$CTXF" ] || _die "context file '$CTXF' is not readable" ;;
    --dry-run)  DRY=yes; shift ;;
    --no-push)  PUSH=no; shift ;;
    -h|--help)  sed -n '2,41p' "$0"; exit 0 ;;
    -*) _die "unknown option '$1'" ;;
    *)  [ -z "$NEW" ] || _die "one new branch name only (got '$NEW' and '$1')"; NEW="$1"; shift ;;
  esac
done
[ -n "$NEW" ] || _die "usage: rename-branch.sh [--worktree <path>] [--context <file>] [--dry-run] [--no-push] <new-branch>"

# Every helper gets the same context, so they cannot resolve different ones.
_ident() { "$IDENT" ${CTXF:+--context} ${CTXF:+"$CTXF"} "$@"; }
_trk()   { "$TRK"   ${CTXF:+--context} ${CTXF:+"$CTXF"} "$@"; }
_sync()  { "$SYNC"  ${CTXF:+--context} ${CTXF:+"$CTXF"} "$@"; }

# --- identity ---------------------------------------------------------------------------------
ID="$(_ident --worktree "$WT" --format env)" || _die "'$WT' is not a baton worktree"
eval "$ID"
OLD="$(git -C "$WT" symbolic-ref --quiet --short HEAD 2>/dev/null)" \
  || _die "HEAD is detached in $WT — there is no branch to rename"
[ "$OLD" != "$NEW" ] || _die "the branch is already named '$NEW'"

# --- checks, all before anything changes ------------------------------------------------------
git check-ref-format --branch "$NEW" >/dev/null 2>&1 || _die "'$NEW' is not a valid branch name"
! git -C "$WT" show-ref --verify --quiet "refs/heads/$NEW" || _die "a local branch '$NEW' already exists"

REG="$(_trk list-branches "$LEAF" 2>/dev/null)" || REG=""
jq -e . >/dev/null 2>&1 <<<"${REG:-null}" || { REG="[]"; _note "could not read the branch registry of $LEAF — it will be left alone"; REG_UNREADABLE=yes; }
OLD_ENTRY="$(jq -c --arg b "$OLD" '[ .[] | select(.branch == $b) ]' <<<"$REG")"
jq -e --arg b "$NEW" 'any(.[]; .branch == $b)' <<<"$REG" >/dev/null \
  && _die "$LEAF's registry already has a branch '$NEW' — renaming onto it would merge two histories"

if jq -e 'any(.[]; .status == "pr-open")' <<<"$OLD_ENTRY" >/dev/null; then
  _die "'$OLD' has an open PR (registry: status pr-open, pr $(jq -r '[.[].pr // empty] | join(",")' <<<"$OLD_ENTRY")). GitHub ties a PR to its head branch — close it, or keep the name"
fi
# The forge, through merge-state.sh. When it cannot be asked (no gh, offline) PR_STATE stays empty
# and the registry check above is the only one.
M="$("$MS" --repo "$WT" --branch "$OLD" --no-fetch --format env ${CTXF:+--context} ${CTXF:+"$CTXF"} 2>/dev/null)" || M=""
PR_STATE=""; PR_NUMBER=""
[ -z "$M" ] || eval "$M"
[ "${PR_STATE:-}" != OPEN ] \
  || _die "'$OLD' has an open PR (#$PR_NUMBER). The forge ties a PR to its head branch — close it, or keep the name"

UPSTREAM="$(git -C "$WT" rev-parse --abbrev-ref --symbolic-full-name "$OLD@{upstream}" 2>/dev/null || true)"
CARRIER="$(git -C "$WT" rev-parse --path-format=absolute --git-dir 2>/dev/null)/baton-identity"
[ -f "$CARRIER" ] && C_STATE=updated || C_STATE=none
if [ "${REG_UNREADABLE:-no}" = yes ] || [ "$(jq length <<<"$OLD_ENTRY")" = 0 ]; then R_STATE=none; else R_STATE=updated; fi

_out() {
  jq -n --arg leaf "$LEAF" --arg from "$OLD" --arg to "$NEW" --arg up "$UPSTREAM" \
        --arg c "$1" --arg r "$2" --argjson dry "$([ "$DRY" = yes ] && echo true || echo false)" \
    '{leaf:$leaf, from:$from, to:$to, old_upstream:$up, carrier:$c, registry:$r, dry_run:$dry}'
}

if [ "$DRY" = yes ]; then
  _out "$([ "$C_STATE" = updated ] && echo would-update || echo none)" \
       "$([ "$R_STATE" = updated ] && echo would-update || echo none)"
  exit 0
fi

# --- act --------------------------------------------------------------------------------------
git -C "$WT" branch -m "$OLD" "$NEW" || _die "git branch -m '$OLD' '$NEW' failed — nothing was changed"
if [ -n "$UPSTREAM" ]; then
  git -C "$WT" branch --unset-upstream "$NEW" >/dev/null 2>&1 || true
  _note "the remote branch $UPSTREAM still has the old name; push '$NEW' with -u, and delete the old remote branch if nothing else uses it"
fi

if [ "$C_STATE" = updated ]; then
  _ident --set-carrier-branch "$WT" --branch "$NEW" >/dev/null \
    || _die "renamed in git, but the identity carrier was not updated — run: $IDENT --set-carrier-branch '$WT' --branch '$NEW'"
else
  _note "no identity carrier in this worktree — nothing to update there"
fi

if [ "$R_STATE" = updated ]; then
  _trk rename-branch "$LEAF" "$OLD" "$NEW" >/dev/null \
    || _die "renamed in git, but NOT in the registry — run: $TRK rename-branch '$LEAF' '$OLD' '$NEW'"
  [ "$PUSH" = no ] || _sync push || true
else
  _note "$LEAF's registry has no entry for '$OLD' — nothing to rename there"
fi

_out "$C_STATE" "$R_STATE"
