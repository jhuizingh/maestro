#!/usr/bin/env bash
# baton — the git and forge half of a REVIEW task: a worktree on somebody else's PR.
#
# A review task (`pr-review` label, kind=review in the identity carrier and the branch registry)
# breaks the "one leaf ⇔ one worktree ⇔ one PR I will merge" model in one place: the branch is
# not ours. This script is the ONLY place that knows how such a branch is fetched, checked out,
# kept in step with the author, and matched back to a task. baton:start --review, baton:resume
# and review-state.sh go through it, so a fork PR is handled the same way everywhere.
#
# VERBS
#   resolve <url|number> [--repo <dir>] [--context <file|->]
#       Ask the forge about the PR and work out which member repo it belongs to. A URL names its own
#       repo; it is matched against the context's member_repos by origin's OWNER/REPO, and a repo
#       that is not a member is an error. A bare number needs --repo. Emits the PR object below.
#   checkout --worktree <path> --branch <b> [--repo <dir>] [--pr-json <file|->]
#       Create the worktree for a PR object (stdin by default) on local branch <b>, tracking the
#       author's head. Reuses <b> if it already exists. Emits {worktree, branch, upstream, head,
#       cross_repo}, plus `previous` on a re-review (below).
#       RE-REVIEW. When <b> is still checked out in another worktree (a closed review leaf's),
#       git would refuse a second checkout, so that worktree is taken over for <path>:
#         reused    it tracks the same upstream this PR names: `git worktree move`d to <path>
#         replaced  it tracks a different one, or could not be moved: removed, then <path> added
#       Either way it ends at the author's current head. Only when review-state.sh says it is
#       clean with nothing of ours unpushed; otherwise exit 1 with nothing touched. Never the
#       primary clone. previous = {action: reused|replaced, worktree: <old path>, leaf: <the
#       old carrier's leaf, or "">}; the caller moves the registry and carrier to the new leaf.
#   sync [--worktree <dir>] [--no-fetch]
#       Fetch the PR head and bring the worktree up to it without ever discarding work of ours.
#       Emits the sync result below.
#   match-leaves --url <url>
#       Read a tracker `list` array on stdin and say which review tasks are for this PR:
#       {open:[ids], closed_latest:id|""}. Pure — no git, no forge, no tracker.
#   rank [--login <user>] [--pr-data <file>] [--timeout <s>] [--jobs <n>]
#       Read a tracker task array on stdin and re-emit it with the review tasks that are waiting
#       on the user first, then those whose state is unknown, then the rest (stable within each),
#       every task carrying review_pending yes|unknown|no and each pr-review task a review_why.
#       A pr-review task whose PR was read also carries the facts read: review_state (our latest
#       submitted review, upper case, or NONE; unknown without a login), review_pushed_since
#       yes|no|unknown (the head moved past the commit our latest review was made on; unknown
#       when either commit could not be read) and review_author (the PR's author, or null).
#       The ONE place the "review waiting on you" rule lives: every listing that ranks tasks
#       (fermata, baton:task-list, session-start's status) asks it.
#       --pr-data is an object {<PR url>: <forge.sh change-get --with reviews>, plus `reviews`:
#       <forge.sh change-reviews>, when read} standing in for the
#       forge (tests, or a caller that already has it, as fermata does). An entry {"error": "<why>"}
#       says the caller could not read that PR. Without --pr-data each open review leaf's PR is
#       read through forge.sh: --timeout seconds per PR (default 10), at most --jobs at once (default 4).
#       A PR that fails or times out makes only its own tasks unknown, never the whole answer.
#       See REVIEW WAITING ON YOU.
#   post [--worktree <dir> | --url <PR url>] [--payload <file|->] [--since <ISO-8601>]
#        [--login <user>] [--dry-run]
#       Post a review from an exact payload, and only against the PR the user decided on. The
#       payload (stdin by default) is {commit_id, event, body, comments:[{path, line, side, body,
#       start_line?, start_side?}]} plus any helper keys of the drafter's own (note, head_moved,
#       drafted_at, ticket_notes, …); only the GitHub fields listed are sent. ticket_notes is
#       baton:resume's: the review's non-blocking notes, handed to hooks.worker.on_review_notes
#       after a successful post — never sent to GitHub. The PR is the review worktree's
#       (branch.<b>.baton-pr, default the current directory), or --url's. See POSTING A REVIEW.
#       Emits the post result below. Posting is outward-facing: run it only after the user has
#       said yes to this exact payload.
#
# WHERE THE AUTHOR'S HEAD LIVES LOCALLY
#   same-repo PR   origin/<head>, the ordinary remote-tracking branch.
#   fork PR        refs/baton/review/<n>, fetched from origin's refs/pull/<n>/head. Pushing to a
#                  fork is out of scope. NOT under refs/remotes/origin/: `git fetch --prune origin`
#                  deletes anything there that origin has no branch for, which would make every
#                  fork review's upstream read [gone] after the next fetch.
#   The local branch tracks it (branch.<b>.remote/merge; remote "." for the fork ref), so @{u},
#   `git status` and branch-prune.sh's [gone] test all work as for any other branch.
#
# BRANCH CONFIG baton keeps for a review branch (removed with the branch by `git branch -D`):
#   branch.<b>.baton-pr      the PR number — so merge-state.sh can be asked with --pr even after
#                            the worktree is gone (branch-prune.sh reads it)
#   branch.<b>.baton-synced  the author's head as of the last checkout/sync. Commits of OURS are
#                            exactly those on HEAD that are on neither @{u} nor this commit; a
#                            force-push leaves the author's old commits on HEAD but on neither
#                            remote ref, and this is what keeps them from reading as ours.
#
# PR object (resolve, and checkout's input):
#   {number, url, title, state, head, base, head_owner, cross_repo, gh_repo, repo_dir, repo_name}
#
# sync result:
#   {result, head, upstream, ours, behind}
#   result: up-to-date | fast-forward | reset | ahead | diverged | dirty | error
#     fast-forward  the author pushed; we had nothing of our own; HEAD moved forward
#     reset         the author force-pushed and we hold no commits of ours: HEAD reset to theirs
#     ahead         we hold commits of ours on top of the author's current head; nothing moved
#     diverged      the author's head moved AND we hold commits of ours: nothing touched — ask
#     dirty         uncommitted changes: nothing touched — ask
#   `ours` counts the commits of ours (see baton-synced above).
#
# post result:
#   {result, pr, commit_id, event, reasons:[…], warnings:[…], stripped:[…], payload, review_url}
#   result: posted | ready (--dry-run, every check passed) | refused | failed (GitHub rejected
#   the POST; reasons holds its message). `payload` is exactly what was (or would be) sent.
#
# POSTING A REVIEW (post). Every check runs and every failure is reported; any one refuses.
#   payload    event is APPROVE, REQUEST_CHANGES or COMMENT; body is not blank; commit_id is a full
#              sha; each comment has a path, a whole-number line, a non-blank body, and side
#              RIGHT (missing → RIGHT). In a review worktree, HEAD is commit_id: the payload is
#              about the code that was reviewed.
#   diff       each comment's line (and start_line) is a RIGHT-side line of that file's diff at
#              the PR's head. A file GitHub gives no patch for (binary, too large) is a warning.
#   PR         it is OPEN, and its head is still commit_id. Its body was not edited since the
#              draft (the author changed it after the user decided: re-queue the decision).
#   activity   nobody but bots and the reviewer commented or reviewed since the draft: issue
#              comments, inline comments and submitted reviews whose time is after --since (or
#              the payload's drafted_at; one of them is required). A bot is whatever the forge
#              marks `bot` (references/forge.md: on GitHub a Bot account, a login ending in
#              [bot], github-actions or Copilot). The reviewer is
#              --login, else `forge.sh whoami`.
#   A refusal means: show the user what changed and draft again. Never retry the same payload.
#
# REVIEW WAITING ON YOU (rank). A task's review_pending is yes when, in order:
#   not labelled pr-review                         → no
#   the leaf is closed                             → no  ("leaf closed")
#   no PR URL in its description or notes          → yes ("leaf open, no PR URL")
#   the PR cannot be read                          → unknown ("PR unreadable (<why>)")
#   the PR is not OPEN (merged or closed)          → no  ("PR merged" / "PR closed")
#   the user is in the PR's reviewRequests         → yes ("review requested")
#   the user has a submitted review, and the PR's head is no longer the commit it was made on
#                                                  → yes ("pushed since your review (<STATE>)")
#   the user has a submitted review on the PR      → no  ("review submitted (<STATE>)")
#   otherwise                                      → yes ("no review submitted yet")
#   An open leaf the user started is itself the instruction to review, so a missing URL counts as
#   yes. A PR that cannot be read (no gh, offline, timed out, deleted) is unknown: it may be
#   waiting, so it must never read as no, and it is not confirmed either. Callers show it as
#   "review status unknown" and keep it beside the waiting ones. A re-request puts the user back in reviewRequests, which wins over an
#   earlier submitted review. Team requests are not resolved to members. An unknown login skips
#   the two user tests and falls through to yes.
#
# Exit status: 0 when the verb answered (a `diverged` or `dirty` sync is an answer). 1 for usage
# errors and for anything that could not be done (no such PR, not a member repo, fetch failed,
# a failed POST). 2 when post refused: nothing was sent.
#
# Requires: git, jq. Every forge read and write goes through scripts/forge.sh (references/forge.md);
# no gh here.

set -uo pipefail

_die() { echo "pr-review: $*" >&2; exit 1; }
_git() { git -C "$REPO" "$@"; }

VERB="${1:-}"; [ $# -gt 0 ] && shift
case "$VERB" in
  resolve|checkout|sync|match-leaves|rank|post) ;;
  -h|--help|"") sed -n '2,/^set -uo pipefail/p' "$0" | sed '$d'; exit 0 ;;
  *) _die "unknown verb '$VERB' (want resolve, checkout, sync, match-leaves, rank or post)" ;;
esac

TARGET=""; REPO=""; CTX_SRC=""; WT=""; BR=""; PR_JSON_SRC="-"; FETCH=yes; URL=""; LOGIN=""; PR_DATA_SRC=""; TIMEOUT=10; JOBS=4
PAYLOAD_SRC="-"; SINCE=""; DRY=no; WT_GIVEN=no
while [ $# -gt 0 ]; do
  case "$1" in
    --repo)     REPO="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --context)  CTX_SRC="${2:-}";     shift 2 || _die "option '$1' needs a value" ;;
    --worktree) WT="${2:-}"; WT_GIVEN=yes; shift 2 || _die "option '$1' needs a value" ;;
    --branch)   BR="${2:-}";          shift 2 || _die "option '$1' needs a value" ;;
    --pr-json)  PR_JSON_SRC="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --url)      URL="${2:-}";         shift 2 || _die "option '$1' needs a value" ;;
    --login)    LOGIN="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --pr-data)  PR_DATA_SRC="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --timeout)  TIMEOUT="${2:-}";     shift 2 || _die "option '$1' needs a value" ;;
    --jobs)     JOBS="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --payload)  PAYLOAD_SRC="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --since)    SINCE="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --dry-run)  DRY=yes; shift ;;
    --no-fetch) FETCH=no; shift ;;
    -*) _die "unknown option '$1'" ;;
    *) [ -z "$TARGET" ] || _die "unexpected argument '$1'"; TARGET="$1"; shift ;;
  esac
done

# The forge, through its seam (references/forge.md). No gh here: forge.sh picks the backend.
FORGE="$(cd "$(dirname "$0")" && pwd)/forge.sh"
FORGE_ARGS=()
_forge() { "$FORGE" ${FORGE_ARGS[@]+"${FORGE_ARGS[@]}"} "$@"; }
# The reason a forge call failed: its last stderr line, without the backend's "forge(x): " prefix.
_why() { grep . "$1" 2>/dev/null | tail -1 | sed -E 's/^forge(\([a-z0-9-]+\))?: //'; }

# The forge repo a clone's origin is ("" if origin is not on a forge).
_origin_repo() { _forge repo-resolve --dir "$1" 2>/dev/null | jq -r '.origin_repo // ""' 2>/dev/null; }

# A PR URL -> "<repo> <number>", or non-zero. Accepts trailing /files, /commits, #anchors.
_parse_url() {
  local u="${1%%#*}" j
  u="${u%%\?*}"
  j="$(_forge url-parse "$u" 2>/dev/null)" || return 1
  jq -r '"\(.repo) \(.number)"' <<<"$j"
}

_context_json() {
  if [ "$CTX_SRC" = "-" ]; then cat
  elif [ -n "$CTX_SRC" ]; then cat "$CTX_SRC" 2>/dev/null
  else "$(dirname "$0")/resolve-context.sh" 2>/dev/null
  fi
}

# The context, read once (stdin can only be read once, and _forge runs in subshells) into a file
# every forge call is handed. One that does not resolve is left to forge.sh's own default.
CTX_FILE=""
if [ "$VERB" != match-leaves ]; then
  CTX_FILE="$(mktemp "${TMPDIR:-/tmp}/baton-pr-review.XXXXXX")" || _die "cannot make a temporary file"
  trap 'rm -f "$CTX_FILE"' EXIT
  _context_json >"$CTX_FILE"
  if jq -e 'type == "object"' "$CTX_FILE" >/dev/null 2>&1; then FORGE_ARGS=(--context "$CTX_FILE")
  else : >"$CTX_FILE"; fi
fi

# Every member repo directory (globs expanded), one per line.
_member_dirs() {
  local ctx="$1" pat p
  while IFS= read -r pat; do
    [ -n "$pat" ] || continue
    pat="${pat/#\~/$HOME}"
    # Word splitting is wanted for the glob, nothing else: member_repos entries are paths.
    for p in $pat; do [ -d "$p" ] && printf '%s\n' "${p%/}"; done
  done < <(jq -r '.member_repos // [] | .[]' <<<"$ctx" 2>/dev/null)
}

# ------------------------------------------------------------------------------------------------
_resolve() {
  [ -n "$TARGET" ] || _die "resolve needs a PR URL or number"
  local gh_repo="" num="" parsed ctx d slug
  if parsed="$(_parse_url "$TARGET")"; then
    gh_repo="${parsed% *}"; num="${parsed#* }"
  else
    case "$TARGET" in '#'*) TARGET="${TARGET#\#}" ;; esac
    case "$TARGET" in ''|*[!0-9]*) _die "'$TARGET' is neither a PR URL nor a PR number" ;; esac
    num="$TARGET"
  fi

  if [ -n "$REPO" ]; then
    [ -d "$REPO" ] || _die "--repo '$REPO' is not a directory"
    slug="$(_origin_repo "$REPO")"
    if [ -n "$gh_repo" ] && [ "$(tr 'A-Z' 'a-z' <<<"$slug")" != "$(tr 'A-Z' 'a-z' <<<"$gh_repo")" ]; then
      _die "the PR is in $gh_repo but $REPO's origin is ${slug:-not on the forge}"
    fi
    [ -n "$gh_repo" ] || gh_repo="$slug"
    [ -n "$gh_repo" ] || _die "$REPO's origin is not on the forge, so PR #$num cannot be looked up"
  elif [ -n "$gh_repo" ]; then
    ctx="$(cat "$CTX_FILE" 2>/dev/null)"
    jq -e . >/dev/null 2>&1 <<<"$ctx" || _die "no context resolves, so $gh_repo cannot be matched to a member repo"
    while IFS= read -r d; do
      slug="$(_origin_repo "$d")"; [ -n "$slug" ] || continue
      # Forge repo names are case-insensitive.
      if [ "$(tr 'A-Z' 'a-z' <<<"$slug")" = "$(tr 'A-Z' 'a-z' <<<"$gh_repo")" ]; then REPO="$d"; break; fi
    done < <(_member_dirs "$ctx")
    [ -n "$REPO" ] || _die "$gh_repo is not a member repo of this context (no member repo's origin is it)"
  else
    _die "PR #$num: a bare number needs --repo (from the task's repo-<name> label, or ask)"
  fi

  local out err
  err="$(mktemp "${TMPDIR:-/tmp}/baton-pr-review.XXXXXX")"
  out="$(_forge change-get "$num" --repo "$gh_repo" --dir "$REPO" 2>"$err")" \
    || { local why; why="$(_why "$err")"; rm -f "$err"; _die "could not read PR #$num in $gh_repo: $why"; }
  rm -f "$err"
  # The PR object's `state` keeps the uppercase spelling it had before the seam.
  jq -c --arg gh_repo "$gh_repo" --arg repo_dir "$REPO" --arg repo_name "$(basename "$REPO")" '
    {number: .number, url: .url, title: (.title // ""), state: (.state // "" | ascii_upcase),
     head: .head.ref, base: .base.ref, head_owner: (.head.owner // ""), cross_repo: (.head.cross_repo == true),
     gh_repo: $gh_repo, repo_dir: $repo_dir, repo_name: $repo_name}' <<<"$out"
}

# ------------------------------------------------------------------------------------------------
# Fetch the author's head for PR <n>; prints the local ref it lives at.
_fetch_head() { # $1 = number, $2 = head, $3 = cross_repo (true|false)
  local n="$1" head="$2" cross="$3"
  if [ "$cross" = true ]; then
    local src; src="$(_forge head-ref "$n" 2>/dev/null)" || _die "the forge names no head ref for PR #$n"
    _git fetch --quiet origin "+$src:refs/baton/review/$n" 2>/dev/null \
      || _die "could not fetch $src from origin"
    printf 'refs/baton/review/%s' "$n"
  else
    _git fetch --quiet origin "+refs/heads/$head:refs/remotes/origin/$head" 2>/dev/null \
      || _die "could not fetch $head from origin (deleted after merge?)"
    printf 'refs/remotes/origin/%s' "$head"
  fi
}

_checkout() {
  [ -n "$WT" ] || _die "checkout needs --worktree"
  [ -n "$BR" ] || _die "checkout needs --branch"
  local pr n head cross ref sha
  if [ "$PR_JSON_SRC" = "-" ]; then pr="$(cat)"; else pr="$(cat "$PR_JSON_SRC" 2>/dev/null)"; fi
  jq -e '.number and .head' >/dev/null 2>&1 <<<"$pr" || _die "checkout needs a PR object (from resolve) on stdin or --pr-json"
  n="$(jq -r .number <<<"$pr")"; head="$(jq -r .head <<<"$pr")"; cross="$(jq -r '.cross_repo // false' <<<"$pr")"
  [ -n "$REPO" ] || REPO="$(jq -r '.repo_dir // empty' <<<"$pr")"
  [ -n "$REPO" ] && [ -d "$REPO" ] || _die "checkout needs --repo (or a PR object with repo_dir)"
  git check-ref-format "refs/heads/$BR" 2>/dev/null || _die "'$BR' is not a valid branch name"

  ref="$(_fetch_head "$n" "$head" "$cross")" || exit 1
  sha="$(_git rev-parse --verify --quiet "$ref^{commit}")" || _die "fetched $ref but cannot read it"

  # The upstream this checkout tracks. A branch already configured with a different one is for a
  # different head (a fork PR that was same-repo, a renamed head), so its worktree is replaced,
  # never reused.
  local want_remote want_merge held="" prev_leaf="" action=""
  if [ "$cross" = true ]; then want_remote=.; want_merge="$ref"
  else want_remote=origin; want_merge="refs/heads/$head"; fi

  if [ ! -e "$WT" ] && _git rev-parse --verify --quiet "refs/heads/$BR" >/dev/null; then
    held="$(_held_by "$BR")"
    if [ -n "$held" ] && [ ! -e "$held" ]; then
      _git worktree prune 2>/dev/null; held="$(_held_by "$BR")"
    fi
  fi
  if [ -n "$held" ]; then
    # A re-review: a closed leaf's worktree still has $BR checked out, and git refuses to check
    # one branch out twice. Take that worktree over for $WT, but only when nothing of ours is in
    # it — review-state.sh is the one judge of "ours", as it is for cleanup.
    [ "$held" != "$(_primary)" ] || _die "$BR is checked out in the primary clone $held — switch it back to its default branch first"
    local rs dirty unpushed
    rs="$("$(dirname "$0")/review-state.sh" --repo "$held" 2>/dev/null)" || rs='{}'
    dirty="$(jq -r '.dirty // "unknown"' <<<"$rs")"; unpushed="$(jq -r '.unpushed // "unknown"' <<<"$rs")"
    [ "$dirty" = no ] && [ "$unpushed" = no ] \
      || _die "$BR is checked out in $held, which holds work of ours (dirty: $dirty, unpushed commits: $unpushed) — nothing was touched; finish or discard it there first"
    prev_leaf="$("$(dirname "$0")/task-identity.sh" --carrier-leaf "$held" 2>/dev/null || true)"
    if [ "$(_git config --get "branch.$BR.remote" 2>/dev/null)" = "$want_remote" ] \
       && [ "$(_git config --get "branch.$BR.merge" 2>/dev/null)" = "$want_merge" ] \
       && _git worktree move "$held" "$WT" 2>/dev/null; then
      action=reused
    else
      _git worktree remove "$held" 2>/dev/null \
        || _die "could not remove $held to replace it (locked, or changed since it was checked)"
      _git worktree add --quiet "$WT" "$BR" 2>/dev/null || _die "could not add a worktree for existing branch $BR"
      action=replaced
    fi
    # Nothing of ours is on it, so bringing it to the author's head loses nothing — the same
    # move a sync makes, whether the author pushed or force-pushed.
    git -C "$WT" reset --quiet --hard "$sha" 2>/dev/null || _die "could not bring $WT to $sha"
    _git config "branch.$BR.baton-synced" "$sha"
  elif [ -e "$WT" ]; then
    [ "$(git -C "$WT" rev-parse --abbrev-ref HEAD 2>/dev/null)" = "$BR" ] \
      || _die "$WT already exists and is not a worktree on $BR"
  elif _git rev-parse --verify --quiet "refs/heads/$BR" >/dev/null; then
    _git worktree add --quiet "$WT" "$BR" 2>/dev/null || _die "could not add a worktree for existing branch $BR"
  else
    _git worktree add --quiet -b "$BR" "$WT" "$sha" 2>/dev/null || _die "could not create worktree $WT on $BR"
    _git config "branch.$BR.baton-synced" "$sha"
  fi

  if [ "$cross" = true ]; then
    _git config "branch.$BR.remote" .
    _git config "branch.$BR.merge" "$ref"
  else
    _git config "branch.$BR.remote" origin
    _git config "branch.$BR.merge" "refs/heads/$head"
  fi
  _git config "branch.$BR.baton-pr" "$n"

  jq -cn --arg wt "$WT" --arg br "$BR" --arg up "$ref" --arg head "$(git -C "$WT" rev-parse HEAD)" \
    --argjson cross "$cross" --arg action "$action" --arg held "$held" --arg pl "$prev_leaf" \
    '{worktree:$wt, branch:$br, upstream:$up, head:$head, cross_repo:$cross}
     + (if $action == "" then {} else {previous: {action:$action, worktree:$held, leaf:$pl}} end)'
}

# The worktree that has refs/heads/$1 checked out, or nothing.
_held_by() {
  _git worktree list --porcelain 2>/dev/null | awk -v b="branch refs/heads/$1" '
    /^worktree / { wt = substr($0, 10) }
    $0 == b      { print wt; exit }'
}
# The primary clone: the first entry git lists.
_primary() { _git worktree list --porcelain 2>/dev/null | awk '/^worktree /{ print substr($0, 10); exit }'; }

# ------------------------------------------------------------------------------------------------
_sync() {
  WT="${WT:-.}"
  REPO="$WT"
  local br n merge remote cross=false head ref up synced ours behind result
  br="$(_git rev-parse --abbrev-ref HEAD 2>/dev/null)" || _die "'$WT' is not a git worktree"
  [ "$br" != HEAD ] || _die "'$WT' is on a detached HEAD"
  n="$(_git config --get "branch.$br.baton-pr" 2>/dev/null || true)"
  [ -n "$n" ] || _die "$br is not a review branch (no branch.$br.baton-pr)"
  remote="$(_git config --get "branch.$br.remote" 2>/dev/null || true)"
  merge="$(_git config --get "branch.$br.merge" 2>/dev/null || true)"
  [ "$remote" = . ] && cross=true
  if [ "$FETCH" = yes ]; then
    head="${merge#refs/heads/}"
    ref="$(_fetch_head "$n" "$head" "$cross")" || {
      jq -cn '{result:"error", head:"", upstream:"", ours:null, behind:null}'; return 0; }
  fi
  up="$(_git rev-parse --verify --quiet '@{u}' 2>/dev/null)" \
    || _die "$br has no upstream — was it created by pr-review.sh checkout?"
  head="$(_git rev-parse HEAD)"
  synced="$(_git config --get "branch.$br.baton-synced" 2>/dev/null || true)"
  [ -n "$synced" ] && ! _git rev-parse --verify --quiet "$synced^{commit}" >/dev/null && synced=""

  # Ours = on HEAD, on neither the author's current head nor where it was when we last synced.
  ours="$(_git rev-list --count HEAD --not "$up" ${synced:+"$synced"} 2>/dev/null)" || ours=""
  behind="$(_git rev-list --count "HEAD..$up" 2>/dev/null)" || behind=""

  if [ -n "$(_git status --porcelain 2>/dev/null)" ]; then
    result=dirty
  elif [ "$head" = "$up" ]; then
    result=up-to-date
  elif _git merge-base --is-ancestor HEAD "$up" 2>/dev/null; then
    _git merge --quiet --ff-only "$up" >/dev/null 2>&1 && result=fast-forward || result=error
  elif [ "$ours" = 0 ]; then
    # A force-push, with nothing of ours to lose: what HEAD has beyond the new head is the
    # author's own rewritten history.
    _git reset --quiet --hard "$up" >/dev/null 2>&1 && result=reset || result=error
  elif [ "$behind" = 0 ]; then
    result=ahead
  else
    result=diverged
  fi
  case "$result" in fast-forward|reset|up-to-date) _git config "branch.$br.baton-synced" "$up" ;; esac

  jq -cn --arg result "$result" --arg head "$(_git rev-parse HEAD)" --arg up "$up" \
    --arg ours "$ours" --arg behind "$behind" \
    '{result:$result, head:$head, upstream:$up,
      ours:($ours | if . == "" then null else tonumber end),
      behind:($behind | if . == "" then null else tonumber end)}'
}

# ------------------------------------------------------------------------------------------------
_match_leaves() {
  [ -n "$URL" ] || _die "match-leaves needs --url"
  local u="${URL%/}"
  # The description holds the URL; match it as a whole token so .../pull/12 never matches
  # .../pull/123. Only tasks labelled pr-review count.
  jq -c --arg u "$u" '
    def esc: gsub("(?<c>[.?*+^$|()\\[\\]{}\\\\])"; "\\\(.c)");
    ($u | esc) as $re
    | [ .[]? | select((.labels // []) | index("pr-review"))
             | select(((.description // "") + " " + (.notes // "")) | test($re + "(?![0-9])")) ]
    | { open: [ .[] | select(.status != "closed") | .id ],
        closed_latest: ([ .[] | select(.status == "closed") ] | sort_by(.closed_at // "") | last | .id // "") }'
}

# ------------------------------------------------------------------------------------------------
# The first PR URL in a task's description, then notes — what match-leaves keys on too.
_JQ_PR_URL='def pr_url: [ ((.description // "") + "\n" + (.notes // ""))
                       | scan("https?://[^\\s/]+/[^\\s/]+/[^\\s/]+/pull/[0-9]+") ] | first // "";'

# Run "$@" for at most $1 seconds (portable: no coreutils timeout on macOS). Touches $2 when it
# had to kill the command. The watchdog's fds go to /dev/null so it never holds a caller's pipe.
_timed() {
  local s="$1" mark="$2" p w rc; shift 2
  "$@" & p=$!
  ( sleep "$s"; touch "$mark"; kill -TERM "$p" ) >/dev/null 2>&1 </dev/null & w=$!
  wait "$p"; rc=$?
  kill "$w" 2>/dev/null; wait "$w" 2>/dev/null
  return "$rc"
}

# Read one PR into $2.json, or say why not in $2.why.
_rank_fetch() { # $1 = url, $2 = path prefix
  if _timed "$TIMEOUT" "$2.to" _forge change-get "$1" --with reviews >"$2.json" 2>"$2.err" \
     && jq -e 'type == "object"' >/dev/null 2>&1 <"$2.json"; then
    # Which commit each review was made on, read only when we reviewed: without it, whether the
    # author pushed since is unknown.
    if [ -n "$LOGIN" ] && jq -e --arg me "$LOGIN" 'any(.latest_reviews[]?;
         ((.login // "") | ascii_downcase) == ($me | ascii_downcase)
         and ((.state // "") | ascii_downcase) != "pending")' >/dev/null 2>&1 <"$2.json" \
       && _timed "$TIMEOUT" "$2.rto" _forge change-reviews "$1" >"$2.rv" 2>/dev/null \
       && jq -e 'type == "array"' >/dev/null 2>&1 <"$2.rv"; then
      jq -c --slurpfile r "$2.rv" '. + {reviews: $r[0]}' "$2.json" >"$2.j2" && mv "$2.j2" "$2.json"
    fi
    return 0
  fi
  if [ -e "$2.to" ]; then echo "timed out after ${TIMEOUT}s" >"$2.why"
  elif [ -s "$2.err" ]; then _why "$2.err" >"$2.why"
  else echo "the forge returned no PR" >"$2.why"; fi
}

_rank() {
  local tasks data url i dir urls=()
  tasks="$(cat)"
  jq -e 'type == "array"' >/dev/null 2>&1 <<<"$tasks" || _die "rank needs a tracker task array on stdin"
  case "$TIMEOUT" in ''|*[!0-9]*|0) _die "--timeout needs a whole number of seconds" ;; esac
  case "$JOBS" in ''|*[!0-9]*|0) _die "--jobs needs a positive whole number" ;; esac
  if [ -n "$PR_DATA_SRC" ]; then
    if [ "$PR_DATA_SRC" = "-" ]; then data="$(cat)"; else data="$(cat "$PR_DATA_SRC" 2>/dev/null)"; fi
    jq -e 'type == "object"' >/dev/null 2>&1 <<<"$data" || _die "--pr-data must be a JSON object keyed by PR URL"
  else
    # Only open review leaves need the forge; each PR is read once.
    while IFS= read -r url; do [ -n "$url" ] && urls+=("$url"); done < <(jq -r "$_JQ_PR_URL"'
      [ .[] | select((.labels // []) | index("pr-review")) | select(.status != "closed") | pr_url ]
      | unique | .[]' <<<"$tasks")
    data='{}'
    if [ "${#urls[@]}" -gt 0 ]; then
      if [ -z "$LOGIN" ]; then
        LOGIN="$(_timed "$TIMEOUT" /dev/null _forge whoami 2>/dev/null | jq -r '.login // empty' 2>/dev/null || true)"
      fi
      dir="$(mktemp -d)" || _die "cannot make a temporary directory"
      # In batches of --jobs: `wait -n` is not in the bash 3.2 macOS ships.
      for i in "${!urls[@]}"; do
        _rank_fetch "${urls[$i]}" "$dir/$i" &
        [ $(( (i + 1) % JOBS )) -ne 0 ] || wait
      done
      wait
      for i in "${!urls[@]}"; do
        if [ -e "$dir/$i.why" ]; then
          data="$(jq -c --arg u "${urls[$i]}" --arg why "$(cat "$dir/$i.why")" '. + {($u): {error: $why}}' <<<"$data")"
        else
          data="$(jq -c --arg u "${urls[$i]}" --slurpfile p "$dir/$i.json" '. + {($u): $p[0]}' <<<"$data")"
        fi
      done
      rm -rf "$dir"
    fi
  fi
  jq -c --argjson data "$data" --arg me "$LOGIN" "$_JQ_PR_URL"'
    def lc: ascii_downcase;
    # A PR as forge.sh change-get --with reviews gives it.
    def requested: [ .review_requests[]? ] | map(select(. != null));
    def reviews: [ .latest_reviews[]? | {login: (.login // ""), state: (.state // "" | ascii_upcase)} ];
    def mine: [ reviews[] | select($me != "" and (.login | lc) == ($me | lc) and .state != "PENDING") ];
    # Our latest review, whether the head moved past the commit it was made on, and the author.
    def facts:
      (mine | last | .state // "NONE") as $state
      | ([ .reviews[]? | select($me != "" and ((.login // "") | lc) == ($me | lc))
           | select((.state // "" | ascii_upcase) != "PENDING") ] | last | .commit_id // null) as $c
      | (.head.sha // null) as $h
      | {review_state: (if $me == "" then "unknown" else $state end),
         review_pushed_since: (if $me == "" then "unknown" elif $state == "NONE" then "no"
                               elif $c == null or $h == null then "unknown"
                               elif $c == $h then "no" else "yes" end),
         review_author: (.author // null)};
    def verdict:
      if ((.labels // []) | index("pr-review")) == null then null
      elif .status == "closed" then ["no", "leaf closed"]
      else pr_url as $u
        | if $u == "" then ["yes", "leaf open, no PR URL"]
          else $data[$u] as $p
          | if $p == null then ["unknown", "PR unreadable (no data for it)"]
            elif ($p | has("error")) then ["unknown", "PR unreadable (\($p.error))"]
            elif ($p.state // "" | lc) != "open" then ["no", "PR \(($p.state // "unknown") | lc)"]
            elif $me != "" and any($p | requested[]; lc == ($me | lc))
              then ["yes", "review requested", ($p | facts)]
            elif ($p | mine | length) > 0 and ($p | facts | .review_pushed_since) == "yes"
              then ["yes", "pushed since your review (\($p | mine | last | .state))", ($p | facts)]
            elif ($p | mine | length) > 0
              then ["no", "review submitted (\($p | mine | last | .state))", ($p | facts)]
            else ["yes", "no review submitted yet", ($p | facts)]
            end
          end
      end;
    map(verdict as $v
        | if $v == null then . + {review_pending: "no"}
          else . + {review_pending: $v[0], review_why: $v[1]} + ($v[2] // {}) end)
    | sort_by({yes: 0, unknown: 1}[.review_pending] // 2)' <<<"$tasks"
}

# ------------------------------------------------------------------------------------------------
# post. Each check appends to the reasons array; nothing is sent unless it stays empty.
_JQ_TIME='def t: sub("\\.[0-9]+Z$"; "Z") | fromdateiso8601;'

# The payload's own problems, before GitHub is asked anything: [reasons].
_JQ_PAYLOAD_CHECKS='
  def blank: (. // "") | tostring | test("^\\s*$");
  [ (if (.event // "") | IN("APPROVE", "REQUEST_CHANGES", "COMMENT") | not
       then "event must be APPROVE, REQUEST_CHANGES or COMMENT (got \(.event // "none"))" else empty end),
    (if .body | blank then "the review body is empty" else empty end),
    (if (.commit_id // "") | test("^[0-9a-f]{40}$") | not
       then "commit_id must be the full sha of the reviewed head (got \(.commit_id // "none"))" else empty end),
    (if (.comments // []) | type != "array" then "comments must be an array" else empty end),
    ( (.comments // []) | if type == "array" then . else [] end | to_entries[] | .key as $i | .value
      | (if (.path // "") | blank then "comment \($i + 1): no path" else empty end),
        (if (.line | type) != "number" or .line != (.line | floor) or .line < 1
           then "comment \($i + 1): line must be a positive whole number" else empty end),
        (if .body | blank then "comment \($i + 1) (\(.path // "?"):\(.line // "?")): empty body" else empty end),
        (if (.side // "RIGHT") != "RIGHT" then "comment \($i + 1) (\(.path // "?"):\(.line // "?")): side must be RIGHT" else empty end),
        (if .start_line != null and ((.start_side // "RIGHT") != "RIGHT" or (.start_line | type) != "number" or .start_line >= (.line // 0))
           then "comment \($i + 1) (\(.path // "?"):\(.line // "?")): start_line must be a RIGHT-side line before line" else empty end) ) ]'

# What is sent: the GitHub fields only, every comment on the RIGHT side.
_JQ_CLEAN='{commit_id, event, body,
            comments: [ (.comments // [])[]
                        | {path, line, side: "RIGHT", body}
                          + (if .start_line != null then {start_line, start_side: "RIGHT"} else {} end) ]}'

_post() {
  local payload since gh_repo="" n="" parsed slug br wt_head reasons warnings clean stripped login
  local pr out files resp err
  if [ "$PAYLOAD_SRC" = "-" ]; then payload="$(cat)"; else payload="$(cat "$PAYLOAD_SRC" 2>/dev/null)"; fi
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"$payload" || _die "post needs a JSON payload object on stdin or --payload"

  since="${SINCE:-$(jq -r '.drafted_at // empty' <<<"$payload")}"
  [ -n "$since" ] || _die "post needs the draft's time: --since <ISO-8601> or drafted_at in the payload"
  jq -en --arg s "$since" "$_JQ_TIME"' $s | t' >/dev/null 2>&1 \
    || _die "'$since' is not a UTC ISO-8601 time (YYYY-MM-DDTHH:MM:SSZ)"

  # Which PR.
  if [ -n "$URL" ]; then
    parsed="$(_parse_url "$URL")" || _die "'$URL' is not a PR URL"
    gh_repo="${parsed% *}"; n="${parsed#* }"
  fi
  if [ -z "$URL" ] || [ "$WT_GIVEN" = yes ]; then
    WT="${WT:-.}"; REPO="$WT"
    br="$(_git rev-parse --abbrev-ref HEAD 2>/dev/null)" || _die "'$WT' is not a git worktree"
    slug="$(_origin_repo "$WT")"
    local wn; wn="$(_git config --get "branch.$br.baton-pr" 2>/dev/null || true)"
    if [ -z "$URL" ]; then
      [ -n "$wn" ] || _die "$br is not a review branch (no branch.$br.baton-pr); pass --url"
      [ -n "$slug" ] || _die "$WT's origin is not on the forge"
      gh_repo="$slug"; n="$wn"
    elif [ -n "$wn" ] && { [ "$wn" != "$n" ] || [ "$(tr 'A-Z' 'a-z' <<<"$slug")" != "$(tr 'A-Z' 'a-z' <<<"$gh_repo")" ]; }; then
      _die "--url names $gh_repo#$n but $WT reviews ${slug:-?}#$wn"
    fi
    wt_head="$(_git rev-parse HEAD)"
  fi

  reasons="$(jq -c "$_JQ_PAYLOAD_CHECKS" <<<"$payload")"
  _reason() { reasons="$(jq -c --arg r "$1" '. + [$r]' <<<"$reasons")"; }
  warnings='[]'
  [ -z "${wt_head:-}" ] || [ "$wt_head" = "$(jq -r '.commit_id // ""' <<<"$payload")" ] \
    || _reason "the payload's commit_id is not the reviewed worktree's HEAD (${wt_head:0:9}): it is not about the code that was reviewed"
  clean="$(jq -c "$_JQ_CLEAN" <<<"$payload")"
  stripped="$(jq -c '[keys[] | select(IN("commit_id", "event", "body", "comments") | not)]' <<<"$payload")"

  # The PR as it is now: state, head, and when its body was last edited.
  err="$(mktemp "${TMPDIR:-/tmp}/baton-pr-review.XXXXXX")"
  _fail() { local why; why="$(_why "$err")"; rm -f "$err"; _die "$1${why:+: $why}"; }
  pr="$(_forge change-get "$n" --repo "$gh_repo" --with edits 2>"$err")" || _fail "could not read PR #$n in $gh_repo"
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"$pr" || _fail "no PR #$n in $gh_repo"

  login="$LOGIN"
  [ -n "$login" ] || login="$(_forge whoami 2>/dev/null | jq -r '.login // empty' 2>/dev/null || true)"
  [ -n "$login" ] || warnings="$(jq -c '. + ["could not learn your forge login: your own comments count as activity"]' <<<"$warnings")"

  # Activity since the draft (comments by their last edit, reviews by submission), and the files.
  local act
  act="$(_forge change-activity "$n" --repo "$gh_repo" --since "$since" 2>"$err")" || _fail "could not list PR #$n's activity"
  files="$(_forge change-files "$n" --repo "$gh_repo" 2>"$err")" || _fail "could not list PR #$n's files"
  rm -f "$err"

  reasons="$(jq -c --argjson pr "$pr" --arg since "$since" --arg me "$login" \
      --argjson act "$act" --argjson p "$payload" "$_JQ_TIME"'
    def lc: ascii_downcase;
    def mine: $me != "" and ((.login // "") | lc) == ($me | lc);
    . + [ (if $pr.state != "open" then "the PR is \($pr.state), not open" else empty end),
          (if ($p.commit_id // "") != ($pr.head.sha // "")
             then "the PR head moved: it is \(($pr.head.sha // "?")[0:9]) now, the payload reviewed \(($p.commit_id // "?")[0:9])" else empty end),
          (if ($pr.body_edited_at // "") != "" and ($pr.body_edited_at | t) > ($since | t)
             then "the PR description was edited at \($pr.body_edited_at) by \($pr.body_edited_by // "someone"), after the draft" else empty end),
          ( $act[] | select((.bot or mine) | not)
            | ({comment: "commented", "inline-comment": "commented inline"}[.kind]
               // "reviewed (\(.state // "" | ascii_upcase))") as $what
            | "\(.login // "someone") \($what) at \(.at), after the draft" ) ]' <<<"$reasons")"

  # Inline comments against the diff at the head.
  local lines
  lines="$(jq -c --argjson files "$files" '
    ($files | map({key: .path, value: .right_lines}) | from_entries) as $d
    | [ (.comments // []) | if type == "array" then . else [] end | to_entries[] | .key as $i | .value
        | select((.line | type) == "number" and (.path | type) == "string") | .path as $f
        | if ($d | has($f)) | not then {r: "comment \($i + 1): \(.path) is not in the PR diff"}
          elif $d[$f] == null then {w: "comment \($i + 1): the forge gave no diff for \(.path), so its line \(.line) is unchecked"}
          else ([.line, (.start_line // empty)] - $d[$f]) as $miss
            | if $miss == [] then empty
              else {r: "comment \($i + 1): \(.path):\($miss | map(tostring) | join(",")) is not a RIGHT-side diff line at the head"} end
          end ]' <<<"$payload")"
  reasons="$(jq -c --argjson l "$lines" '. + [$l[] | .r // empty]' <<<"$reasons")"
  warnings="$(jq -c --argjson l "$lines" '. + [$l[] | .w // empty]' <<<"$warnings")"

  _emit() { # $1 = result, $2 = review url
    jq -cn --arg result "$1" --arg pr "$(jq -r .url <<<"$pr")" --argjson clean "$clean" \
      --argjson reasons "$reasons" --argjson warnings "$warnings" --argjson stripped "$stripped" --arg url "${2:-}" \
      '{result: $result, pr: $pr, commit_id: $clean.commit_id, event: $clean.event, reasons: $reasons,
        warnings: $warnings, stripped: $stripped, payload: $clean, review_url: $url}'
  }
  # Fail closed: a check that could not run (bad JSON from gh, a jq error) must never read as
  # "no reasons".
  local v
  for v in "$reasons" "$warnings" "$clean" "$stripped"; do
    jq -e 'type == "array" or type == "object"' >/dev/null 2>&1 <<<"$v" \
      || _die "a check could not be completed, so nothing was posted"
  done
  if ! jq -e 'length == 0' >/dev/null <<<"$reasons"; then _emit refused; exit 2; fi
  if [ "$DRY" = yes ]; then _emit ready; return 0; fi

  # The forge's review payload: lowercase event, comments on the new side (the backend's own
  # spelling, GitHub's RIGHT, is its business).
  local fp; fp="$(jq -c '{commit_id, event: (.event | ascii_downcase), body,
                         comments: [ .comments[] | {path, line, body} + (if .start_line != null then {start_line} else {} end) ]}' <<<"$clean")"
  err="$(mktemp "${TMPDIR:-/tmp}/baton-pr-review.XXXXXX")"
  if resp="$(_forge review-post "$n" --repo "$gh_repo" --payload - <<<"$fp" 2>"$err")" \
     && jq -e '.id' >/dev/null 2>&1 <<<"$resp"; then
    rm -f "$err"
    _emit posted "$(jq -r '.url // ""' <<<"$resp")"
  else
    reasons="$(jq -c --arg r "$(_why "$err" | head -c 400)" '. + [$r]' <<<"$reasons")"
    rm -f "$err"
    _emit failed; exit 1
  fi
}

case "$VERB" in
  post)         _post ;;
  rank)         _rank ;;
  resolve)      _resolve ;;
  checkout)     _checkout ;;
  sync)         _sync ;;
  match-leaves) _match_leaves ;;
esac
