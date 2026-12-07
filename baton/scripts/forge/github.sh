#!/usr/bin/env bash
# baton — forge backend: GitHub, through `gh`. Called by scripts/forge.sh, never directly; the
# contract (verbs, the change object, exit statuses) is references/forge.md.
#
# This is the ONE file in baton that runs `gh`. Everything GitHub-shaped stops here: `MERGED`,
# `statusCheckRollup`, `reviewRequests`, `headRefOid` and the REST paths are mapped into the
# seam's lowercase shapes before anything leaves.
#
# The `gh` command lines keep the argument order baton's scripts used before the seam existed
# (`gh pr view <selector> …`, `gh api --paginate <path>`, `gh api --method POST <path> …`), and
# the hermetic tests' gh stubs dispatch on exactly those positions.
#
# Requires: jq, git; gh for every verb that talks to GitHub (exit 6 without it).

set -uo pipefail

FORGE=github
CONFIG="${BATON_FORGE_CONFIG:-}"; [ -n "$CONFIG" ] || CONFIG='{}'

_die()   { echo "forge(github): $*" >&2; exit 1; }
_none()  { echo "forge(github): $*" >&2; exit 3; }
_unreachable() { echo "forge(github): $*" >&2; exit 5; }
_need_gh() { command -v gh >/dev/null 2>&1 || { echo "forge(github): gh is not installed" >&2; exit 6; }; }

VERB="${1:-}"; [ $# -gt 0 ] && shift

# --- common options ----------------------------------------------------------------------------
REPO=""; DIR="."; SEL=""; WITH=""; SINCE=""; STATE=open; REVIEW_ME=""; TITLE=""; BODY=""
HAVE_BODY=""; DRAFT=""; BASE=""; HEAD=""; METHOD=merge; MATCH_HEAD=""; PAYLOAD_SRC=""
VISIBILITY=private; CLONE=""; OWNER=""; NAME=""
POS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --repo)     [ $# -ge 2 ] || _die "$1 needs a value"; REPO="$2"; shift 2 ;;
    --dir)      [ $# -ge 2 ] || _die "$1 needs a value"; DIR="$2"; shift 2 ;;
    --with)     [ $# -ge 2 ] || _die "$1 needs a value"; WITH="$WITH,$2"; shift 2 ;;
    --since)    [ $# -ge 2 ] || _die "$1 needs a value"; SINCE="$2"; shift 2 ;;
    --state)    [ $# -ge 2 ] || _die "$1 needs a value"; STATE="$2"; shift 2 ;;
    --review-requested-me) REVIEW_ME=1; shift ;;
    --title)    [ $# -ge 2 ] || _die "$1 needs a value"; TITLE="$2"; shift 2 ;;
    --body)     [ $# -ge 2 ] || _die "$1 needs a value"; BODY="$2"; HAVE_BODY=1; shift 2 ;;
    --draft)    DRAFT=1; shift ;;
    --base)     [ $# -ge 2 ] || _die "$1 needs a value"; BASE="$2"; shift 2 ;;
    --head)     [ $# -ge 2 ] || _die "$1 needs a value"; HEAD="$2"; shift 2 ;;
    --method)   [ $# -ge 2 ] || _die "$1 needs a value"; METHOD="$2"; shift 2 ;;
    --match-head) [ $# -ge 2 ] || _die "$1 needs a value"; MATCH_HEAD="$2"; shift 2 ;;
    --payload)  [ $# -ge 2 ] || _die "$1 needs a value"; PAYLOAD_SRC="$2"; shift 2 ;;
    --private)  VISIBILITY=private; shift ;;
    --public)   VISIBILITY=public; shift ;;
    --clone)    [ $# -ge 2 ] || _die "$1 needs a value"; CLONE="$2"; shift 2 ;;
    --owner)    [ $# -ge 2 ] || _die "$1 needs a value"; OWNER="$2"; shift 2 ;;
    --name)     [ $# -ge 2 ] || _die "$1 needs a value"; NAME="$2"; shift 2 ;;
    --) shift; POS+=("$@"); break ;;
    -*) _die "$VERB: unknown option '$1'" ;;
    *) POS+=("$1"); shift ;;
  esac
done
[ -d "$DIR" ] || _die "--dir '$DIR' is not a directory"

# --- repositories ------------------------------------------------------------------------------
# A remote URL → OWNER/REPO (github.com) or HOST/OWNER/REPO (Enterprise); "" if not GitHub-shaped.
_slug() {
  local u="${1%/}" host path
  u="${u%.git}"
  case "$u" in
    *://*) u="${u#*://}"; u="${u#*@}"; host="${u%%/*}"; path="${u#*/}"; host="${host%%:*}" ;;
    *@*:*) u="${u#*@}";   host="${u%%:*}"; path="${u#*:}" ;;
    *) return 0 ;;
  esac
  case "$path" in */*/*|/*|*/|'') return 0 ;; */*) ;; *) return 0 ;; esac
  if [ "$host" = github.com ]; then printf '%s' "$path"; else printf '%s/%s' "$host" "$path"; fi
}

# A change URL → "REPO NUMBER"; fails if it is not one.
_parse_url() {
  local u="${1#*://}" host rest o r n
  [ "$u" != "$1" ] || return 1
  host="${u%%/*}"; rest="${u#*/}"
  o="${rest%%/*}"; rest="${rest#*/}"; r="${rest%%/*}"; rest="${rest#*/}"
  case "$rest" in pull/*) ;; *) return 1 ;; esac
  n="${rest#pull/}"; n="${n%%[/#?]*}"
  case "$n" in ''|*[!0-9]*) return 1 ;; esac
  [ -n "$o" ] && [ -n "$r" ] || return 1
  if [ "$host" = github.com ]; then printf '%s/%s %s' "$o" "$r" "$n"; else printf '%s/%s/%s %s' "$host" "$o" "$r" "$n"; fi
}

# HOST/OWNER/REPO → `--hostname HOST` for gh api, and the OWNER/REPO path.
_api_host=(); _api_repo=""
_split_repo() {
  case "$1" in
    */*/*) _api_host=(--hostname "${1%%/*}"); _api_repo="${1#*/}" ;;
    *)     _api_host=(); _api_repo="$1" ;;
  esac
}

_git() { git -C "$DIR" "$@"; }

# Which repo holds this clone's PRs. Never let gh guess: in a fork with an `upstream` remote and no
# `gh repo set-default`, gh picks upstream, where the fork's own PRs are invisible (jbh-2sg).
#   1. the remote `gh repo set-default` chose (`remote.<r>.gh-resolved`)
#   2. origin, where the branch was pushed
# The URL is read raw from config so an insteadOf rewrite can't hide the GitHub coordinates.
_repo_resolve() {
  local resolved key val remote="" repo="" origin
  resolved="$(_git config --get-regexp '^remote\..*\.gh-resolved$' 2>/dev/null | head -n1 || true)"
  if [ -n "$resolved" ]; then
    key="${resolved%% *}"; val="${resolved#* }"
    remote="${key#remote.}"; remote="${remote%.gh-resolved}"
    # Current gh writes `base`; older versions wrote the OWNER/REPO itself.
    case "$val" in base|'') repo="$(_slug "$(_git config --get "remote.$remote.url" 2>/dev/null)")" ;;
                   *)       repo="$val" ;; esac
  fi
  if [ -z "$repo" ]; then
    remote=origin
    repo="$(_slug "$(_git config --get remote.origin.url 2>/dev/null)")"
  fi
  [ -n "$repo" ] || remote=""
  origin="$(_slug "$(_git config --get remote.origin.url 2>/dev/null)")"
  # A fork's branch PR'd upstream is headed `<fork-owner>:<branch>` there.
  local head_owner=""
  if [ -n "$repo" ] && [ -n "$origin" ] \
     && [ "$(tr 'A-Z' 'a-z' <<<"$repo")" != "$(tr 'A-Z' 'a-z' <<<"$origin")" ]; then
    head_owner="${origin%/*}"; head_owner="${head_owner##*/}"
  fi
  jq -cn --arg repo "$repo" --arg remote "$remote" --arg origin "$origin" --arg ho "$head_owner" \
    '{repo:$repo, remote:$remote, origin_repo:$origin, head_owner:$ho}'
}

# --- running gh --------------------------------------------------------------------------------
# _gh <args…>: run gh in --dir; stdout in $OUT, stderr in $ERR, status returned.
OUT=""; ERR=""
_gh() {
  local ef rc
  ef="$(mktemp "${TMPDIR:-/tmp}/baton-forge.XXXXXX")"
  OUT="$( (cd "$DIR" && gh "$@") 2>"$ef" )"; rc=$?
  ERR="$(cat "$ef" 2>/dev/null)"; rm -f "$ef"
  return "$rc"
}
# After a failed _gh: exit 3 when GitHub said there is no such PR, else 5.
_gh_failed() { # $1 = what was being asked
  local why; why="$(printf '%s\n%s\n' "$ERR" "$OUT" | grep . | tail -1)"
  if grep -qiE 'no pull requests found|could not resolve to a pullrequest|HTTP 404' <<<"$ERR"; then
    _none "${why:-$1: not found}"
  fi
  _unreachable "${why:-$1: gh failed}"
}

# The selector as gh takes it, and --repo when one is known (from --repo, or the URL itself).
_sel() {
  SEL="${POS[0]:-}"
  [ -n "$SEL" ] || _die "$VERB needs a change selector (number, URL or branch)"
  case "$SEL" in '#'*) SEL="${SEL#\#}" ;; esac
  local p r
  if [ -z "$REPO" ] && p="$(_parse_url "$SEL")"; then REPO="${p% *}"; return 0; fi
  # No --repo: the clone's own (repo-resolve), never gh's guess. A branch of a fork whose PRs go
  # upstream is `<fork-owner>:<branch>` there. With no forge-shaped remote, gh is left to guess.
  if [ -z "$REPO" ] && _git rev-parse --git-dir >/dev/null 2>&1; then
    r="$(_repo_resolve)"
    REPO="$(jq -r '.repo' <<<"$r")"
    p="$(jq -r '.head_owner' <<<"$r")"
    case "$SEL" in *[!0-9]*) case "$SEL" in *:*) ;; *) [ -z "$p" ] || SEL="$p:$SEL" ;; esac ;; esac
  fi
}
_repo_args() { [ -n "$REPO" ] && printf '%s\n' --repo "$REPO"; return 0; }

# The selector as a number, asking GitHub when it is a branch. Sets NUM (and REPO for a URL).
NUM=""
_number() {
  _sel
  local p
  if p="$(_parse_url "$SEL")"; then NUM="${p#* }"; return 0; fi
  case "$SEL" in *[!0-9]*) ;; *) NUM="$SEL"; return 0 ;; esac
  local ra=(); [ -n "$REPO" ] && ra=(--repo "$REPO")
  _gh pr view "$SEL" ${ra[@]+"${ra[@]}"} --json number,url || _gh_failed "PR for $SEL"
  NUM="$(jq -r '.number // empty' <<<"$OUT" 2>/dev/null)"
  [ -n "$NUM" ] || _unreachable "gh returned no PR number for $SEL"
  if [ -z "$REPO" ]; then p="$(_parse_url "$(jq -r '.url // ""' <<<"$OUT")")" && REPO="${p% *}"; fi
}
# A REST path needs the repo; from --repo, a URL, or this clone.
_need_repo() {
  [ -n "$REPO" ] || REPO="$(_repo_resolve | jq -r .repo)"
  [ -n "$REPO" ] || _die "$VERB: no --repo given and $DIR has no GitHub remote"
}

# `gh api --paginate` emits one array per page: one merged array, or fail.
_api_list() { # $1 = path
  _split_repo "$REPO"
  _gh api --paginate "$1" ${_api_host[@]+"${_api_host[@]}"} || _gh_failed "$1"
  OUT="$(jq -sc 'add // []' <<<"$OUT" 2>/dev/null)" || _unreachable "gh returned something that is not JSON for $1"
  [ -n "$OUT" ] || OUT='[]'
}

# --- the change object -------------------------------------------------------------------------
_JQ_DEFS='
  def lc: ascii_downcase;
  def bot: (.type // .author.type // "") == "Bot"
           or ((.login // "") | lc | (endswith("[bot]") or IN("github-actions", "copilot")));
  def review: {login: (.author.login // .user.login // ""), state: ((.state // "") | lc),
               submitted_at: (.submittedAt // .submitted_at // null),
               commit_id: ((.commit_id // .commit.oid // "") | if . == "" then null else . end),
               bot: ((.author // .user // {}) | bot)};
  # Each check'"'"'s latest run, oldest first. A check is a workflow job (workflow + name) or a
  # commit status (its context); a re-run or a concurrency-cancelled duplicate supersedes the
  # earlier run of the same check, so only the latest one counts. Ties keep the earlier entry.
  def check_runs:
    [ .statusCheckRollup // [] | to_entries[] | .key as $i | .value
      | if has("context") or .__typename == "StatusContext" then
          {key: "ctx:\(.context // "")", name: (.context // ""),
           state: (.state // "" | if IN("FAILURE", "ERROR") then "failing"
                   elif IN("PENDING", "EXPECTED") then "pending" else "passing" end),
           url: (.targetUrl // null), at: "\(.createdAt // "")|"}
        else
          {key: "run:\(.workflowName // "")/\(.name // "")", name: (.name // ""),
           state: (if (.status // "COMPLETED") != "COMPLETED" then "pending"
                   elif (.conclusion // "" | IN("FAILURE", "ERROR", "CANCELLED", "TIMED_OUT",
                         "ACTION_REQUIRED", "STARTUP_FAILURE")) then "failing"
                   else "passing" end),
           url: (.detailsUrl // null), at: "\(.startedAt // .createdAt // "")|\(.completedAt // "")"}
        end
      | . + {i: $i} | if (.key | test("[:/]$")) then .key += "#\($i)" else . end ]
    | group_by(.key) | map(sort_by(.at, -.i) | last) | sort_by(.at, .i);
  def change($forge; $repo; $with):
    {forge: $forge, repo: $repo, number, url, title: (.title // ""), author: (.author.login // null),
     state: ((.state // "") | lc), draft: (.isDraft == true), merged_at: (.mergedAt // null),
     head: {ref: (.headRefName // null), sha: (.headRefOid // null),
            owner: (.headRepositoryOwner.login // null), cross_repo: (.isCrossRepository == true)},
     base: {ref: (.baseRefName // null)},
     mergeable: (.mergeable // "" | if . == "MERGEABLE" then "yes" elif . == "CONFLICTING" then "no" else "unknown" end)}
    + (if ($with | any(.[]; . == "checks")) then
        (check_runs | map(del(.key, .at, .i))) as $r
        | [$r[] | select(.state == "failing") | .name] as $f
        | [$r[] | select(.state == "pending") | .name] as $p
        | {checks: {state: (if ($f | length) > 0 then "failing" elif ($p | length) > 0 then "pending"
                            elif ($r | length) == 0 then "none" else "passing" end),
                    failing: $f, pending: $p, runs: $r}}
       else {} end)
    + (if ($with | any(.[]; . == "reviews")) then
        {review_decision: (.reviewDecision // "" | lc | if . == "" then "none" else . end),
         review_requests: [.reviewRequests[]? | (.login // .slug // .name) | select(. != null)],
         latest_reviews: [.latestReviews[]? | review]}
       else {} end)
    + (if ($with | any(.[]; . == "edits")) then
        {body_edited_at: (.lastEditedAt // null), body_edited_by: (.editor.login // null)}
       else {} end);'

_with_list() { tr ',' '\n' <<<"$WITH" | grep . | sort -u | jq -Rsc 'split("\n") | map(select(. != ""))'; }

_change_get() {
  _sel
  local with fields p repo q
  with="$(_with_list)"
  for p in $(jq -r '.[]' <<<"$with"); do
    case "$p" in checks|reviews|edits) ;; *) _die "change-get: unknown --with group '$p' (checks, reviews, edits)" ;; esac
  done
  fields=number,url,title,author,state,isDraft,mergedAt,headRefName,headRefOid,headRepositoryOwner,isCrossRepository,baseRefName,mergeable
  jq -e 'any(.[]; . == "checks")'  >/dev/null <<<"$with" && fields="$fields,statusCheckRollup"
  jq -e 'any(.[]; . == "reviews")' >/dev/null <<<"$with" && fields="$fields,reviewDecision,reviewRequests,latestReviews"
  if jq -e 'any(.[]; . == "edits")' >/dev/null <<<"$with"; then
    # `gh pr view --json` has no lastEditedAt: GraphQL, which needs a number and an OWNER/REPO.
    _number; _need_repo; _split_repo "$REPO"
    case "$_api_repo" in */*/*) _die "change-get: '$REPO' is not OWNER/REPO" ;; esac
    q='query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){number url title author{login} state isDraft mergedAt headRefName headRefOid headRepositoryOwner{login} isCrossRepository baseRefName mergeable lastEditedAt editor{login}}}}'
    _gh api graphql -f query="$q" -F owner="${_api_repo%/*}" -F name="${_api_repo#*/}" -F number="$NUM" \
        ${_api_host[@]+"${_api_host[@]}"} || _gh_failed "PR #$NUM in $REPO"
    OUT="$(jq -c '.data.repository.pullRequest // empty' <<<"$OUT" 2>/dev/null)" \
      || _unreachable "gh returned something that is not JSON for PR #$NUM"
    [ -n "$OUT" ] || _none "no PR #$NUM in $REPO"
  else
    local ra=(); [ -n "$REPO" ] && ra=(--repo "$REPO")
    _gh pr view "$SEL" ${ra[@]+"${ra[@]}"} --json "$fields" || _gh_failed "PR for $SEL"
    jq -e 'type == "object"' >/dev/null 2>&1 <<<"$OUT" || _unreachable "gh returned something that is not JSON for $SEL"
  fi
  repo="$REPO"
  if [ -z "$repo" ] && p="$(_parse_url "$(jq -r '.url // ""' <<<"$OUT")")"; then repo="${p% *}"; fi
  jq -c --arg forge "$FORGE" --arg repo "$repo" --argjson with "$with" "$_JQ_DEFS"' change($forge; $repo; $with)' <<<"$OUT" \
    || _unreachable "could not read gh's answer for $SEL"
}

# --- verbs -------------------------------------------------------------------------------------
case "$VERB" in
  capabilities)
    jq -cn --arg t "$FORGE" '{type: $t, tools: ["gh"],
      verbs: ["repo-resolve", "url-parse", "whoami", "head-ref", "repo-create", "change-get",
              "change-list", "change-create", "change-merge", "change-diff", "change-files",
              "change-reviews", "change-activity", "checks-wait", "checks-log", "review-post",
              "capabilities"]}'
    ;;

  repo-resolve)
    if [ -n "$OWNER$NAME" ]; then
      # A repo named by the context (github.owner) rather than read from a clone.
      [ -n "$OWNER" ] && [ -n "$NAME" ] || _die "repo-resolve: --owner and --name go together"
      host="$(jq -r '.host // empty' <<<"$CONFIG")"
      repo="$OWNER/$NAME"; [ -z "$host" ] || [ "$host" = github.com ] || repo="$host/$repo"
      jq -cn --arg repo "$repo" '{repo:$repo, remote:"", origin_repo:"", head_owner:""}'
    else
      _git rev-parse --git-dir >/dev/null 2>&1 || _die "repo-resolve: '$DIR' is not a git repository"
      _repo_resolve
    fi
    ;;

  url-parse)
    [ "${#POS[@]}" -eq 1 ] || _die "usage: url-parse <url>"
    p="$(_parse_url "${POS[0]}")" || { echo "forge(github): '${POS[0]}' is not a PR URL" >&2; exit 3; }
    jq -cn --arg repo "${p% *}" --argjson n "${p#* }" '{repo:$repo, number:$n}'
    ;;

  head-ref)
    [ "${#POS[@]}" -eq 1 ] && [[ "${POS[0]}" =~ ^[1-9][0-9]*$ ]] || _die "usage: head-ref <number>"
    printf 'refs/pull/%s/head\n' "${POS[0]}"
    ;;

  whoami)
    _need_gh
    host="$(jq -r '.host // empty' <<<"$CONFIG")"
    ha=(); [ -z "$host" ] || [ "$host" = github.com ] || ha=(--hostname "$host")
    _gh api user --jq .login ${ha[@]+"${ha[@]}"} || _unreachable "could not learn your GitHub login: $(grep . <<<"$ERR" | tail -1)"
    login="$(head -1 <<<"$OUT")"
    [ -n "$login" ] || _unreachable "gh returned no login"
    jq -cn --arg l "$login" '{login:$l}'
    ;;

  repo-create)
    _need_gh
    [ "${#POS[@]}" -eq 1 ] || _die "usage: repo-create <OWNER/REPO> [--private|--public] [--clone <dir>]"
    REPO="${POS[0]}"
    _gh repo create "$REPO" "--$VISIBILITY" || _die "could not create $REPO: $(grep . <<<"$ERR$OUT" | tail -1)"
    url="$(grep -Eo 'https?://[^ ]+' <<<"$OUT" | head -1)"
    if [ -n "$CLONE" ]; then
      _gh repo clone "$REPO" "$CLONE" || _die "created $REPO but could not clone it to $CLONE: $(grep . <<<"$ERR" | tail -1)"
    fi
    jq -cn --arg repo "$REPO" --arg url "$url" '{repo:$repo, url:$url}'
    ;;

  change-get)
    _need_gh; _change_get
    ;;

  change-list)
    _need_gh
    case "$STATE" in open|merged|closed|all) ;; *) _die "change-list: --state must be open, merged, closed or all" ;; esac
    [ -n "$REPO" ] || REPO="$(_repo_resolve | jq -r .repo)"
    la=(--state "$STATE" --json number,url,title,author,state,isDraft,mergedAt,headRefName,headRefOid,headRepositoryOwner,isCrossRepository,baseRefName,mergeable)
    [ -n "$REPO" ] && la+=(--repo "$REPO")
    [ -n "$REVIEW_ME" ] && la+=(--search "review-requested:@me")
    _gh pr list "${la[@]}" || _gh_failed "PRs in ${REPO:-$DIR}"
    jq -c --arg forge "$FORGE" --arg repo "$REPO" "$_JQ_DEFS"' [ .[] | change($forge; $repo; []) ]' <<<"$OUT" \
      || _unreachable "gh returned something that is not JSON for the PR list"
    ;;

  change-create)
    _need_gh
    [ -n "$TITLE" ] || _die "change-create needs --title"
    [ -n "$HAVE_BODY" ] || _die "change-create needs --body (it may be empty)"
    ca=(pr create --title "$TITLE" --body "$BODY")
    [ -n "$DRAFT" ] && ca+=(--draft)
    [ -n "$BASE" ]  && ca+=(--base "$BASE")
    [ -n "$HEAD" ]  && ca+=(--head "$HEAD")
    [ -n "$REPO" ]  && ca+=(--repo "$REPO")
    _gh "${ca[@]}" || _die "gh pr create failed: $(printf '%s\n%s\n' "$ERR" "$OUT" | grep . | tail -1)"
    url="$(grep -Eo 'https?://[^ ]+/pull/[0-9]+' <<<"$OUT" | tail -1)"
    [ -n "$url" ] || _unreachable "gh pr create printed no PR URL"
    POS=("$url"); REPO=""; _change_get
    ;;

  change-merge)
    _need_gh; _sel
    case "$METHOD" in merge|squash|rebase) ;; *) _die "change-merge: --method must be merge, squash or rebase" ;; esac
    ma=(pr merge "$SEL"); [ -n "$REPO" ] && ma+=(--repo "$REPO")
    ma+=("--$METHOD"); [ -n "$MATCH_HEAD" ] && ma+=(--match-head-commit "$MATCH_HEAD")
    _gh "${ma[@]}" || _die "gh pr merge $SEL failed: $(printf '%s\n%s\n' "$ERR" "$OUT" | grep . | tail -1)"
    jq -cn '{merged: true}'
    ;;

  change-diff)
    _need_gh; _sel
    ra=(); [ -n "$REPO" ] && ra=(--repo "$REPO")
    _gh pr diff "$SEL" ${ra[@]+"${ra[@]}"} || _gh_failed "diff of $SEL"
    printf '%s\n' "$OUT"
    ;;

  change-files)
    _need_gh; _number; _need_repo; _split_repo "$REPO"
    _api_list "repos/$_api_repo/pulls/$NUM/files?per_page=100"
    jq -c '
      def right_lines:
        reduce (split("\n")[]) as $l ({n: null, s: []};
          if ($l | startswith("@@")) then .n = ($l | capture("\\+(?<c>[0-9]+)") | .c | tonumber)
          elif .n == null or ($l | startswith("-")) or ($l | startswith("\\")) then .
          else .s += [.n] | .n += 1 end) | .s;
      [ .[] | {path: .filename, right_lines: (if .patch then (.patch | right_lines) else null end)} ]' <<<"$OUT"
    ;;

  change-reviews)
    _need_gh; _number; _need_repo; _split_repo "$REPO"
    _api_list "repos/$_api_repo/pulls/$NUM/reviews"
    jq -c "$_JQ_DEFS"'
      [ to_entries[] | select((.value.state // "") != "PENDING") ]
      | sort_by([(.value.submitted_at // ""), .key]) | map(.value | review)' <<<"$OUT"
    ;;

  change-activity)
    _need_gh
    [ -n "$SINCE" ] || _die "change-activity needs --since <ISO-8601>"
    _number; _need_repo; _split_repo "$REPO"
    _api_list "repos/$_api_repo/issues/$NUM/comments?per_page=100&since=$SINCE"; ic="$OUT"
    _api_list "repos/$_api_repo/pulls/$NUM/comments?per_page=100&since=$SINCE";  rc="$OUT"
    _api_list "repos/$_api_repo/pulls/$NUM/reviews?per_page=100";                rv="$OUT"
    jq -cn --argjson ic "$ic" --argjson rc "$rc" --argjson rv "$rv" --arg since "$SINCE" "$_JQ_DEFS"'
      def t: sub("\\.[0-9]+Z$"; "Z") | fromdateiso8601;
      def after($k): (.[$k] // "") as $v | $v != "" and ($v | t) > ($since | t);
      [ ($ic[] | select(after("updated_at")) | {login: (.user.login // ""), bot: (.user | bot), kind: "comment", at: .updated_at}),
        ($rc[] | select(after("updated_at")) | {login: (.user.login // ""), bot: (.user | bot), kind: "inline-comment", at: .updated_at}),
        ($rv[] | select((.state // "") != "PENDING" and after("submitted_at"))
               | {login: (.user.login // ""), bot: (.user | bot), kind: "review", at: .submitted_at, state: (.state | lc)}) ]
      | sort_by(.at)'
    ;;

  checks-wait)
    _need_gh; _sel
    ra=(); [ -n "$REPO" ] && ra=(--repo "$REPO")
    # gh exits non-zero when a check failed as well as when it could not ask: the caller reads the
    # outcome from change-get --with checks, so only "no such PR" is reported here.
    _gh pr checks "$SEL" --watch ${ra[@]+"${ra[@]}"}
    grep -qi 'no pull requests found' <<<"$ERR" && _none "no PR for $SEL"
    [ -z "$OUT" ] || printf '%s\n' "$OUT"
    exit 0
    ;;

  checks-log)
    _need_gh; _sel
    ra=(); [ -n "$REPO" ] && ra=(--repo "$REPO")
    _gh pr checks "$SEL" --json name,state,link ${ra[@]+"${ra[@]}"}
    jq -e 'type == "array"' >/dev/null 2>&1 <<<"$OUT" || _gh_failed "checks of $SEL"
    runs="$(jq -r '[ .[] | select(.state == "FAILURE" or .state == "ERROR" or .state == "CANCELLED" or .state == "TIMED_OUT")
                     | .link // "" | (capture("/actions/runs/(?<id>[0-9]+)") | .id)? ] | unique | .[]' <<<"$OUT")"
    names="$(jq -r '.[] | select(.state == "FAILURE" or .state == "ERROR" or .state == "CANCELLED" or .state == "TIMED_OUT") | .name' <<<"$OUT")"
    [ -n "$names" ] || { echo "no failing checks on $SEL"; exit 0; }
    printf 'failing checks:\n%s\n' "$(sed 's/^/  /' <<<"$names")"
    for id in $runs; do
      echo; echo "=== run $id ==="
      _gh run view "$id" --log-failed ${ra[@]+"${ra[@]}"} && printf '%s\n' "$OUT" \
        || echo "(could not read the log of run $id: $(grep . <<<"$ERR" | tail -1))"
    done
    [ -n "$runs" ] || echo "(none of them is a GitHub Actions run, so there is no log to fetch here)"
    ;;

  review-post)
    _need_gh; _number; _need_repo; _split_repo "$REPO"
    case "$_api_repo" in */*/*) _die "review-post: '$REPO' is not OWNER/REPO" ;; esac
    [ -n "$PAYLOAD_SRC" ] || PAYLOAD_SRC=-
    if [ "$PAYLOAD_SRC" = - ]; then payload="$(cat)"; else payload="$(cat "$PAYLOAD_SRC" 2>/dev/null)"; fi
    body="$(jq -c '
      if type != "object" then error("not an object") else . end
      | {commit_id, event: (.event | ascii_upcase), body,
         comments: [ (.comments // [])[] | {path, line, side: "RIGHT", body}
                     + (if .start_line != null then {start_line, start_side: "RIGHT"} else {} end) ]}' \
      <<<"$payload" 2>/dev/null)" || _die "review-post: the payload is not a review payload object"
    _gh api --method POST "repos/$_api_repo/pulls/$NUM/reviews" --input - ${_api_host[@]+"${_api_host[@]}"} <<<"$body" \
      || _die "GitHub rejected the review: $(printf '%s\n%s\n' "$OUT" "$ERR" | grep . | head -c 400 | tr '\n' ' ')"
    jq -ce '{id, url: (.html_url // "")} | select(.id != null)' <<<"$OUT" 2>/dev/null \
      || _die "GitHub rejected the review: $(head -c 400 <<<"$OUT" | tr '\n' ' ')"
    ;;

  "") _die "no verb given" ;;
  *) _die "unknown verb '$VERB'" ;;
esac
