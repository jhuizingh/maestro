#!/usr/bin/env bash
# baton — answer the two questions a REVIEW task's close-out and cleanup need, for one worktree:
#
#   1. What is OUR latest effective review on this PR?          (informational only)
#   2. Does this worktree hold work of ours that exists nowhere else?   (the one safeguard)
#
# It sits beside merge-state.sh and is shaped like it: every caller (baton:finish, baton:status,
# baton:cleanup-worktrees) asks the same script, the forge being unavailable is a degraded answer and
# never a failure, and nothing here decides anything — cleanup-verdict.sh does that.
#
# EFFECTIVE REVIEW STATE. Our latest review that is APPROVED, CHANGES_REQUESTED or DISMISSED; a
# later plain COMMENTED review does not revoke an approval, which matches GitHub's own
# reviewDecision. Approved-then-changes-requested is CHANGES_REQUESTED; a dismissed approval reads
# DISMISSED (GitHub rewrites the review's own state). Only COMMENTED reviews → COMMENTED. None →
# NONE. Unsubmitted (PENDING) reviews are ignored. When the login or the reviews cannot be read
# the answer is `unknown` — and because closing a review never depends on it, `unknown` blocks
# nothing.
#
# UNPUSHED. Commits on HEAD that are on none of: the author's head (@{u}); the author's head as of
# our last sync (branch.<b>.baton-synced, kept by pr-review.sh); the remote's default branch
# (<remote>/HEAD). The second is what keeps a force-push from making the author's OLD commits look
# like ours, and what still answers once the PR merges and GitHub deletes its branch (@{u} gone).
# The third covers a review never synced. Any one baseline is enough; none at all → unknown.
#
# Usage:
#   review-state.sh [--repo <worktree>] [--pr <n> --gh-repo <OWNER/REPO> | --pr-url <url>]
#                   [--login <user>] [--reviews-json <file|->] [--format json|env]
#                   [--context <file|->]
#
#   --repo          the worktree; default cwd
#   --pr/--gh-repo  which PR to read reviews for (--gh-repo is the forge's repo path, as
#                   `forge.sh url-parse` gives it); or --pr-url, which names both
#   --login         whose reviews count; default `forge.sh whoami`
#   --reviews-json  the PR's reviews array instead of asking the forge (tests, or a caller that
#                   already has it): forge.sh change-reviews' shape, or GitHub's REST one
#   --context       the resolved context, handed to forge.sh
#   With neither --pr nor --pr-url nor --reviews-json, review_state is `unknown`.
#
# JSON fields / env vars:
#   review_state   REVIEW_STATE   APPROVED | CHANGES_REQUESTED | DISMISSED | COMMENTED | NONE | unknown
#   review_login   REVIEW_LOGIN   whose reviews were read ("" if unknown)
#   unpushed       UNPUSHED       yes | no | unknown
#   unpushed_count UNPUSHED_COUNT number, or "" when unknown
#   upstream       UPSTREAM       the ref @{u} resolves to ("" if none)
#   dirty          REVIEW_DIRTY   yes | no | unknown
#
# Exit status: 0 whenever it answered, including with `unknown`s. 1 only for a usage error.
#
# Requires: git, jq; the forge (scripts/forge.sh; GitHub: gh) unless --reviews-json and --login
# are both given.

set -uo pipefail

_die() { echo "review-state: $*" >&2; exit 1; }

REPO="."; PR=""; GH_REPO_ARG=""; PR_URL=""; LOGIN=""; REVIEWS_SRC=""; FORMAT=json; CONTEXT_SRC=""
while [ $# -gt 0 ]; do
  case "$1" in
    --repo)         REPO="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --pr)           PR="${2:-}";          shift 2 || _die "option '$1' needs a value" ;;
    --gh-repo)      GH_REPO_ARG="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --pr-url)       PR_URL="${2:-}";      shift 2 || _die "option '$1' needs a value" ;;
    --login)        LOGIN="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --reviews-json) REVIEWS_SRC="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --format)       FORMAT="${2:-json}";  shift 2 || _die "option '$1' needs a value" ;;
    --context)      CONTEXT_SRC="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    -h|--help)      sed -n '2,48p' "$0"; exit 0 ;;
    *) _die "unknown argument '$1'" ;;
  esac
done
case "$FORMAT" in json|env) ;; *) _die "unknown --format '$FORMAT' (want json or env)" ;; esac
case "$PR" in ''|*[!0-9]*) [ -z "$PR" ] || _die "--pr must be a number (got '$PR')" ;; esac
[ -d "$REPO" ] || _die "--repo '$REPO' is not a directory"
_git() { git -C "$REPO" "$@"; }

FORGE="$(cd "$(dirname "$0")" && pwd)/forge.sh"
_forge() { "$FORGE" ${CONTEXT_SRC:+--context} ${CONTEXT_SRC:+"$CONTEXT_SRC"} "$@"; }

if [ -n "$PR_URL" ]; then
  P="$(_forge url-parse "$PR_URL" 2>/dev/null)" || _die "--pr-url '$PR_URL' is not a PR URL"
  PR="$(jq -r .number <<<"$P")"; GH_REPO_ARG="$(jq -r .repo <<<"$P")"
fi

# --- 2. work of ours ----------------------------------------------------------------------------
UPSTREAM=""; UNPUSHED=unknown; UNPUSHED_COUNT=""; DIRTY=unknown
if _git rev-parse --git-dir >/dev/null 2>&1; then
  if _git status --porcelain >/dev/null 2>&1; then
    [ -z "$(_git status --porcelain 2>/dev/null)" ] && DIRTY=no || DIRTY=yes
  fi
  UP_SHA="$(_git rev-parse --verify --quiet '@{u}' 2>/dev/null || true)"
  [ -n "$UP_SHA" ] && UPSTREAM="$(_git rev-parse --symbolic-full-name '@{u}' 2>/dev/null || true)"
  BR="$(_git rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
  SYNCED="$(_git config --get "branch.$BR.baton-synced" 2>/dev/null || true)"
  [ -n "$SYNCED" ] && ! _git rev-parse --verify --quiet "$SYNCED^{commit}" >/dev/null && SYNCED=""
  # The remote's default branch: whatever is already on it is not ours-only. Remote "." is a fork
  # review's PR ref, whose default branch is still origin's.
  REMOTE="$(_git config --get "branch.$BR.remote" 2>/dev/null || true)"
  case "$REMOTE" in ''|.) REMOTE=origin ;; esac
  BASE_SHA="$(_git rev-parse --verify --quiet "refs/remotes/$REMOTE/HEAD^{commit}" 2>/dev/null || true)"
  # Any one baseline answers. Once the PR merges and its branch is deleted, @{u} is gone but
  # baton-synced still holds the author's head — the commit outlives the pruned ref.
  if [ -n "$UP_SHA$SYNCED$BASE_SHA" ]; then
    UNPUSHED_COUNT="$(_git rev-list --count HEAD --not ${UP_SHA:+"$UP_SHA"} ${SYNCED:+"$SYNCED"} ${BASE_SHA:+"$BASE_SHA"} 2>/dev/null || true)"
    case "$UNPUSHED_COUNT" in
      0) UNPUSHED=no ;;
      ''|*[!0-9]*) UNPUSHED_COUNT=""; UNPUSHED=unknown ;;
      *) UNPUSHED=yes ;;
    esac
  fi
fi

# --- 1. our effective review ---------------------------------------------------------------------
REVIEW_STATE=unknown
REVIEWS=""
if [ -n "$REVIEWS_SRC" ]; then
  if [ "$REVIEWS_SRC" = "-" ]; then REVIEWS="$(cat)"; else REVIEWS="$(cat "$REVIEWS_SRC" 2>/dev/null || true)"; fi
elif [ -n "$PR" ] && [ -n "$GH_REPO_ARG" ]; then
  REVIEWS="$(_forge change-reviews "$PR" --repo "$GH_REPO_ARG" --dir "$REPO" 2>/dev/null || true)"
fi
if [ -z "$LOGIN" ] && [ -n "$REVIEWS" ]; then
  LOGIN="$(_forge whoami 2>/dev/null | jq -r '.login // empty' 2>/dev/null || true)"
fi
if [ -n "$REVIEWS" ] && [ -n "$LOGIN" ] && jq -e 'type == "array"' >/dev/null 2>&1 <<<"$REVIEWS"; then
  # Reviews in the forge seam's shape ({login, state, submitted_at}, lowercase), or as GitHub's
  # REST API gives them ({user.login, state, submitted_at}, uppercase) through --reviews-json.
  REVIEW_STATE="$(jq -r --arg me "$LOGIN" '
    [ .[] | {login: (.login // .user.login // ""), state: ((.state // "") | ascii_upcase), submitted_at}
          | select(.state != "PENDING") | select((.login | ascii_downcase) == ($me | ascii_downcase)) ]
    | to_entries | sort_by([(.value.submitted_at // ""), .key]) | map(.value) as $mine
    | ([ $mine[] | select(.state == "APPROVED" or .state == "CHANGES_REQUESTED" or .state == "DISMISSED") ]
       | last | .state)
      // (if any($mine[]; .state == "COMMENTED") then "COMMENTED" else "NONE" end)' <<<"$REVIEWS" 2>/dev/null || true)"
  [ -n "$REVIEW_STATE" ] || REVIEW_STATE=unknown
fi

case "$FORMAT" in
  json)
    jq -n --arg rs "$REVIEW_STATE" --arg login "$LOGIN" --arg unpushed "$UNPUSHED" \
      --arg count "$UNPUSHED_COUNT" --arg up "$UPSTREAM" --arg dirty "$DIRTY" \
      '{review_state:$rs, review_login:$login, unpushed:$unpushed,
        unpushed_count:($count | if . == "" then null else tonumber end),
        upstream:$up, dirty:$dirty}'
    ;;
  env)
    _q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
    printf 'export REVIEW_STATE=%s\n'   "$(_q "$REVIEW_STATE")"
    printf 'export REVIEW_LOGIN=%s\n'   "$(_q "$LOGIN")"
    printf 'export UNPUSHED=%s\n'       "$(_q "$UNPUSHED")"
    printf 'export UNPUSHED_COUNT=%s\n' "$(_q "$UNPUSHED_COUNT")"
    printf 'export UPSTREAM=%s\n'       "$(_q "$UPSTREAM")"
    printf 'export REVIEW_DIRTY=%s\n'   "$(_q "$DIRTY")"
    ;;
esac
