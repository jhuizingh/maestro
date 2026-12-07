#!/usr/bin/env bash
# baton — tests for the forge seam: scripts/forge.sh and scripts/forge/github.sh.
#
# What is pinned, and why:
#
#   NO gh OUTSIDE THE BACKEND. The rule references/forge.md states, as `bd` has for the tracker:
#                         no skill, script, hook or shell file calls `gh` except
#                         scripts/forge/github.sh. Without a test the count of direct callers
#                         grows again, one skill at a time (CLAUDE.md, "Interface first").
#   SELECTION.            --type, then integration.forge, then github; an unknown or malformed
#                         type is an error, never a silent fallback. The schema's enum lists
#                         exactly the backends that exist. The backend gets its own block
#                         (`github:`) as BATON_FORGE_CONFIG.
#   THE SHAPES.           GitHub's vocabulary (MERGED, statusCheckRollup, reviewRequests,
#                         headRefOid, REST review objects) never crosses the seam: every enum
#                         comes out lowercase, in the change object of references/forge.md.
#   EXIT STATUSES.        3 (no such change), 5 (could not ask) and 6 (no gh) stay apart, because
#                         merge-state.sh's no-pr / error / unavailable depend on it.
#   REPO RESOLUTION.      With no --repo, the clone's own repo (never gh's guess), and a fork's
#                         branch selector gets its `<owner>:` prefix.
#
# Hermetic: `gh` is a stub on PATH that logs its arguments, HOME is a temp dir, and no context
# resolves unless a test hands one over. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
FORGE="$HERE/forge.sh"
SCHEMA="$ROOT/references/context.schema.json"
for f in "$FORGE" "$HERE/forge/github.sh" "$SCHEMA"; do [ -r "$f" ] || { echo "not found: $f" >&2; exit 2; }; done
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo "git is required" >&2; exit 2; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }

unset BATON_CONTEXT BATON_WORKSPACES CLAUDE_PLUGIN_ROOT XDG_CONFIG_HOME
export HOME="$TMP/home"; mkdir -p "$HOME"
export BATON_REGISTRY="$TMP/no-registry.yaml"
export GIT_CONFIG_GLOBAL="$TMP/gitconfig" GIT_CONFIG_NOSYSTEM=1
git config --global user.name t; git config --global user.email t@t

# --- the gh stub -------------------------------------------------------------------------------
# `pr view <sel>` answers $GH_FIX/view.json unless the selector is `none` (no PR) or `down`
# (an error that is not "no PR"). `api --paginate <path>` answers $GH_FIX/<last path part>.json.
STUBBIN="$TMP/bin"; mkdir -p "$STUBBIN"
cat >"$STUBBIN/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$GH_LOG"
case "$1 $2" in
  "pr view")
    case "$3" in
      none) echo "no pull requests found for branch \"none\"" >&2; exit 1 ;;
      down) echo "error connecting to api.github.com" >&2; exit 1 ;;
    esac
    cat "$GH_FIX/view.json" ;;
  "pr create") echo "https://github.com/o/r/pull/12" ;;
  "pr merge") echo "merged" ;;
  "pr diff") echo "diff --git a/x b/x" ;;
  "pr list") echo "[$(cat "$GH_FIX/view.json")]" ;;
  "api user") echo "me" ;;
  "api graphql") cat "$GH_FIX/graphql.json" ;;
  "api --paginate") k="${3%%\?*}"; k="${k##*/}"; cat "$GH_FIX/$k.json" 2>/dev/null || echo '[]' ;;
  "api --method") cat >"$GH_FIX/posted.json"; echo '{"id":9,"html_url":"https://github.com/o/r/pull/7#r9"}' ;;
  *) echo "gh stub: unexpected $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$STUBBIN/gh"
export PATH="$STUBBIN:$PATH" GH_LOG="$TMP/gh.log" GH_FIX="$TMP/fix"; mkdir -p "$GH_FIX"; : >"$GH_LOG"

cat >"$GH_FIX/view.json" <<'EOF'
{"number":7,"url":"https://github.com/o/r/pull/7","title":"T","author":{"login":"pat"},"state":"OPEN","isDraft":true,
 "mergedAt":null,"headRefName":"feat","headRefOid":"abc123","headRepositoryOwner":{"login":"o"},
 "isCrossRepository":false,"baseRefName":"main","mergeable":"CONFLICTING",
 "statusCheckRollup":[{"name":"lint","status":"COMPLETED","conclusion":"SUCCESS"},
                      {"name":"test","status":"COMPLETED","conclusion":"TIMED_OUT","detailsUrl":"t"},
                      {"context":"ci/legacy","state":"PENDING","targetUrl":"l"}],
 "reviewDecision":"CHANGES_REQUESTED","reviewRequests":[{"login":"sam"},{"slug":"core"}],
 "latestReviews":[{"author":{"login":"pat"},"state":"CHANGES_REQUESTED","submittedAt":"2026-01-02T00:00:00Z"}]}
EOF
cat >"$GH_FIX/graphql.json" <<'EOF'
{"data":{"repository":{"pullRequest":{"number":7,"url":"https://github.com/o/r/pull/7","state":"MERGED",
 "headRefOid":"abc123","lastEditedAt":"2026-01-03T00:00:00Z","editor":{"login":"o"}}}}}
EOF
cat >"$GH_FIX/reviews.json" <<'EOF'
[{"user":{"login":"x"},"state":"APPROVED","submitted_at":"2026-01-02T00:00:00Z","commit_id":"abc123"},
 {"user":{"login":"renovate[bot]","type":"Bot"},"state":"COMMENTED","submitted_at":"2026-01-01T00:00:00Z"},
 {"user":{"login":"y"},"state":"PENDING"}]
EOF
cat >"$GH_FIX/comments.json" <<'EOF'
[{"user":{"login":"pat"},"updated_at":"2026-01-05T00:00:00Z"},
 {"user":{"login":"old"},"updated_at":"2025-12-01T00:00:00Z"}]
EOF
cat >"$GH_FIX/files.json" <<'EOF'
[{"filename":"a.sh","patch":"@@ -1,2 +1,3 @@\n x\n-y\n+z\n+w"},{"filename":"bin.png"}]
EOF

_F() { "$FORGE" --context - "$@" <<<'{}'; }

# ==============================================================================================
echo "selection"
_eq "default backend is github"  "$(_F capabilities | jq -r .type)" "github"
_eq "integration.forge selects"  "$("$FORGE" --context - capabilities <<<'{"integration":{"forge":"github"}}' | jq -r .type)" "github"
"$FORGE" --context - capabilities <<<'{"integration":{"forge":"gitlab"}}' >/dev/null 2>"$TMP/err"
_eq "an unknown forge is an error"   "$?" "1"
_has "…naming what exists"           "$(cat "$TMP/err")" "implemented backends: github"
"$FORGE" --type 'Bad/x' capabilities >/dev/null 2>&1; _eq "a malformed type is an error" "$?" "1"
"$FORGE" --context - capabilities <<<'not json' >/dev/null 2>&1; _eq "a context that is not JSON is an error" "$?" "1"
_eq "no context resolves: github" "$("$FORGE" capabilities | jq -r .type)" "github"
_eq "capabilities declares gh"     "$(_F capabilities | jq -c .tools)" '["gh"]'
_eq "the backend gets its own block" \
    "$("$FORGE" --context - repo-resolve --owner a --name b <<<'{"github":{"host":"ghe.corp"}}' | jq -r .repo)" "ghe.corp/a/b"
_eq "github.com needs no host prefix" \
    "$("$FORGE" --context - repo-resolve --owner a --name b <<<'{"github":{"host":"github.com"}}' | jq -r .repo)" "a/b"
_eq "schema enum == scripts/forge/*.sh" \
    "$(jq -r '.properties.integration.properties.forge.enum[]' "$SCHEMA" | sort | tr '\n' ' ')" \
    "$(cd "$HERE/forge" && ls -1 *.sh | sed 's/\.sh$//' | sort | tr '\n' ' ')"

# ==============================================================================================
echo "capabilities answers without gh"
NOGH="$TMP/nogh"; mkdir -p "$NOGH"
for b in jq bash cat mktemp dirname grep sed tr head tail sort rm git; do
  command -v "$b" >/dev/null 2>&1 && ln -sf "$(command -v "$b")" "$NOGH/$b"
done
_eq "capabilities, no gh" "$(PATH="$NOGH" bash "$FORGE" --context - capabilities <<<'{}' | jq -r .type)" "github"
PATH="$NOGH" bash "$FORGE" --context - change-get 7 --repo o/r <<<'{}' >/dev/null 2>"$TMP/err"
_eq "change-get, no gh: exit 6" "$?" "6"
_has "…saying so" "$(cat "$TMP/err")" "gh is not installed"

# ==============================================================================================
echo "change-get: the change object"
C="$(_F change-get feat --repo o/r --with checks,reviews)"
_eq "state lowercase"              "$(jq -r .state <<<"$C")" "open"
_eq "draft"                        "$(jq -r .draft <<<"$C")" "true"
_eq "head"                         "$(jq -c .head <<<"$C")" '{"ref":"feat","sha":"abc123","owner":"o","cross_repo":false}'
_eq "base"                         "$(jq -r .base.ref <<<"$C")" "main"
_eq "mergeable no"                 "$(jq -r .mergeable <<<"$C")" "no"
_eq "repo"                         "$(jq -r .repo <<<"$C")" "o/r"
_eq "checks: failing wins"         "$(jq -c '.checks | del(.runs)' <<<"$C")" '{"state":"failing","failing":["test"],"pending":["ci/legacy"]}'
_eq "checks: each run, with its url" "$(jq -c '[.checks.runs[] | [.name, .state, .url]]' <<<"$C")" \
    '[["lint","passing",null],["test","failing","t"],["ci/legacy","pending","l"]]'
_eq "review decision"              "$(jq -r .review_decision <<<"$C")" "changes_requested"
_eq "review requests, team too"    "$(jq -c .review_requests <<<"$C")" '["sam","core"]'
_eq "latest reviews"               "$(jq -c .latest_reviews <<<"$C")" \
    '[{"login":"pat","state":"changes_requested","submitted_at":"2026-01-02T00:00:00Z","commit_id":null,"bot":false}]'
_eq "author"                       "$(jq -r .author <<<"$C")" "pat"
_eq "no GitHub field leaks"        "$(jq -r '[paths | map(tostring) | join(".")] | map(select(test("Ref|Rollup|Requests|Reviews|isDraft|mergedAt"))) | length' <<<"$C")" "0"
_eq "groups only when asked"       "$(_F change-get feat --repo o/r | jq -c '[has("checks"), has("review_decision")]')" "[false,false]"
# Superseded runs (a re-run, a concurrency-cancelled duplicate) don't count; only each check's
# latest run does. The shape of a real PR: cancelled duplicates, then skipped/success.
cp "$GH_FIX/view.json" "$GH_FIX/view.keep"
jq -c '.statusCheckRollup = [
  {__typename:"CheckRun",workflowName:"Charts",name:"Merge",status:"COMPLETED",conclusion:"CANCELLED",startedAt:"2026-11-12T19:13:16Z"},
  {__typename:"CheckRun",workflowName:"Charts",name:"Merge",status:"COMPLETED",conclusion:"SUCCESS",startedAt:"2026-11-12T19:13:25Z"},
  {__typename:"CheckRun",workflowName:"Lint",name:"lint",status:"COMPLETED",conclusion:"SUCCESS",startedAt:"2026-11-12T19:00:00Z"},
  {__typename:"CheckRun",workflowName:"Lint",name:"lint",status:"COMPLETED",conclusion:"FAILURE",startedAt:"2026-11-12T19:10:00Z",detailsUrl:"lf"},
  {__typename:"CheckRun",workflowName:"Plan",name:"plan",status:"COMPLETED",conclusion:"TIMED_OUT",startedAt:"2026-11-12T19:00:00Z"},
  {__typename:"CheckRun",workflowName:"Plan",name:"plan",status:"COMPLETED",conclusion:"SUCCESS",startedAt:"2026-11-12T19:20:00Z"},
  {__typename:"CheckRun",workflowName:"Plan",name:"plan",status:"IN_PROGRESS",startedAt:"2026-11-12T19:20:00Z"},
  {__typename:"StatusContext",context:"ci/legacy",state:"SUCCESS",createdAt:"2026-11-12T18:00:00Z"}]' \
  "$GH_FIX/view.keep" >"$GH_FIX/view.json"
S="$(_F change-get feat --repo o/r --with checks | jq -c .checks)"
mv "$GH_FIX/view.keep" "$GH_FIX/view.json"
_eq "superseded runs are ignored"  "$(jq -c '[.state, .failing, .pending]' <<<"$S")" '["failing",["lint"],[]]'
_eq "…one run per check, oldest first, a tie keeping the first" \
    "$(jq -c '[.runs[] | [.name, .state]]' <<<"$S")" \
    '[["ci/legacy","passing"],["lint","failing"],["Merge","passing"],["plan","passing"]]'
_eq "the gh call: selector at \$3, --repo before --json" "$(tail -1 "$GH_LOG" | cut -d' ' -f1-5)" "pr view feat --repo o/r"
_F change-get 7 --with bogus >/dev/null 2>&1; _eq "an unknown --with group is a usage error" "$?" "1"
E="$(_F change-get 7 --repo o/r --with edits)"
_eq "edits through GraphQL"        "$(jq -c '[.state, .head.sha, .body_edited_at, .body_edited_by]' <<<"$E")" \
    '["merged","abc123","2026-01-03T00:00:00Z","o"]'
_has "…with owner and name apart"  "$(grep graphql "$GH_LOG" | tail -1)" "owner=o -F name=r -F number=7"

echo "change-get: exit statuses"
_F change-get none --repo o/r >/dev/null 2>"$TMP/err"; _eq "no PR: exit 3" "$?" "3"
_has "…gh's reason, unprefixed" "$(cat "$TMP/err")" 'forge(github): no pull requests found'
_F change-get down --repo o/r >/dev/null 2>&1; _eq "an error that is not 'no PR': exit 5" "$?" "5"
_F change-get >/dev/null 2>&1; _eq "no selector: usage error" "$?" "1"

# ==============================================================================================
echo "repositories"
_repo() { # $1 = dir, $2 = origin url, [$3 = upstream url]
  git init -q "$1"; git -C "$1" remote add origin "$2"
  [ -z "${3:-}" ] || git -C "$1" remote add upstream "$3"
}
_repo "$TMP/plain" git@github.com:me/plain.git
_eq "origin"                     "$(_F repo-resolve --dir "$TMP/plain" | jq -c .)" '{"repo":"me/plain","remote":"origin","origin_repo":"me/plain","head_owner":""}'
_repo "$TMP/fork" https://github.com/me/qmk.git https://github.com/them/qmk.git
git -C "$TMP/fork" config remote.upstream.gh-resolved base
_eq "set-default upstream: a fork" "$(_F repo-resolve --dir "$TMP/fork" | jq -c '[.repo, .remote, .head_owner]')" '["them/qmk","upstream","me"]'
: >"$GH_LOG"; _F change-get feat --dir "$TMP/fork" >/dev/null
_eq "no --repo: the clone's, fork-prefixed" "$(cut -d' ' -f1-5 "$GH_LOG")" "pr view me:feat --repo them/qmk"
: >"$GH_LOG"; _F change-get 7 --dir "$TMP/fork" >/dev/null
_eq "…but never a number"          "$(cut -d' ' -f1-5 "$GH_LOG")" "pr view 7 --repo them/qmk"
_repo "$TMP/ghe" ssh://git@ghe.corp:2222/me/x.git
_eq "Enterprise host kept"       "$(_F repo-resolve --dir "$TMP/ghe" | jq -r .repo)" "ghe.corp/me/x"
_repo "$TMP/local" /srv/git/x.git
_eq "no forge remote: empty"     "$(_F repo-resolve --dir "$TMP/local" | jq -r .repo)" ""
: >"$GH_LOG"; _F change-get feat --dir "$TMP/local" >/dev/null
_eq "…and gh is left to guess"   "$(grep -c -- --repo "$GH_LOG")" "0"
_eq "url-parse"                  "$(_F url-parse 'https://github.com/o/r/pull/12/files#x' | jq -c .)" '{"repo":"o/r","number":12}'
_eq "url-parse, Enterprise"      "$(_F url-parse https://ghe.corp/o/r/pull/3 | jq -r .repo)" "ghe.corp/o/r"
_F url-parse https://github.com/o/r/issues/3 >/dev/null 2>&1; _eq "an issue URL is not a change: exit 3" "$?" "3"
_eq "head-ref"                   "$(_F head-ref 7)" "refs/pull/7/head"
_eq "whoami"                     "$(_F whoami | jq -c .)" '{"login":"me"}'

# ==============================================================================================
echo "reviews, activity, files"
R="$(_F change-reviews 7 --repo o/r)"
_eq "reviews: oldest first, pending left out, lowercase, bots marked" \
    "$(jq -c 'map([.login, .state, .bot])' <<<"$R")" '[["renovate[bot]","commented",true],["x","approved",false]]'
_eq "reviews: the commit each was made on, null when not given" \
    "$(jq -c 'map(.commit_id)' <<<"$R")" '[null,"abc123"]'
A="$(_F change-activity 7 --repo o/r --since 2026-01-01T12:00:00Z)"
_eq "activity after --since, by kind" "$(jq -c 'map([.kind, .login])' <<<"$A")" \
    '[["review","x"],["comment","pat"],["inline-comment","pat"]]'
_F change-activity 7 --repo o/r >/dev/null 2>&1; _eq "activity needs --since" "$?" "1"
_eq "files: new-side lines, null without a patch" "$(_F change-files 7 --repo o/r | jq -c .)" \
    '[{"path":"a.sh","right_lines":[1,2,3]},{"path":"bin.png","right_lines":null}]'

# ==============================================================================================
echo "writes"
_eq "change-create returns the change" "$(_F change-create --title t --body b --draft | jq -r .number)" "7"
_has "…--draft passed"               "$(grep '^pr create' "$GH_LOG" | tail -1)" "--draft"
_F change-create --title t >/dev/null 2>&1; _eq "change-create needs --body" "$?" "1"
: >"$GH_LOG"
_eq "change-merge"                   "$(_F change-merge 7 --repo o/r --match-head abc | jq -c .)" '{"merged":true}'
_eq "…merge commit, pinned head"     "$(cat "$GH_LOG")" "pr merge 7 --repo o/r --merge --match-head-commit abc"
_F change-merge 7 --method octopus >/dev/null 2>&1; _eq "an unknown merge method is a usage error" "$?" "1"
_eq "change-diff is text"            "$(_F change-diff 7 --repo o/r)" "diff --git a/x b/x"
_eq "change-list"                    "$(_F change-list --repo o/r --review-requested-me | jq -c 'map(.number)')" "[7]"
_has "…asks for review requests"     "$(grep '^pr list' "$GH_LOG" | tail -1)" "review-requested:@me"
# _F feeds the context on stdin, so the payload goes with a context file instead.
echo '{}' >"$TMP/ctx.json"
P="$("$FORGE" --context "$TMP/ctx.json" review-post 7 --repo o/r --payload - <<<'{"commit_id":"abc","event":"request_changes","body":"b","comments":[{"path":"a.sh","line":3,"body":"c","start_line":2}],"note":"x"}')"
_eq "review-post returns id and url" "$(jq -c . <<<"$P")" '{"id":9,"url":"https://github.com/o/r/pull/7#r9"}'
_eq "…GitHub's own shape sent"       "$(jq -c . "$GH_FIX/posted.json")" \
    '{"commit_id":"abc","event":"REQUEST_CHANGES","body":"b","comments":[{"path":"a.sh","line":3,"side":"RIGHT","body":"c","start_line":2,"start_side":"RIGHT"}]}'

# ==============================================================================================
echo "no gh outside the backend"
# A gh CALL: `gh <subcommand>` or `command -v gh`, on a line that is not a comment. Prose that
# names gh in a code span, or a message string ("gh is not installed"), is not a call. In
# Markdown only fenced code is read, since that is what a skill runs.
RE='(^|[^A-Za-z0-9_./-])gh[[:space:]]+(pr|api|repo|run|issue|auth|release|workflow|search|browse|label)([[:space:]]|$)|command -v gh([^A-Za-z0-9_-]|$)'
_eq "the pattern catches a call"      "$(printf '%s\n' 'x="$(gh pr view 1)"' 'command -v gh >/dev/null' | grep -cE "$RE")" "2"
_eq "…and not a message"              "$(printf '%s\n' 'echo "gh is not installed"' 'see `gh` docs' | grep -cE "$RE")" "0"
HITS=""
while IFS= read -r f; do
  case "$f" in "$HERE/forge/"*|"$HERE"/test-*) continue ;; esac
  h="$(grep -nE "$RE" "$f" | grep -vE '^[0-9]+:[[:space:]]*#' || true)"
  [ -z "$h" ] || HITS="$HITS$(sed "s|^|${f#$ROOT/}:|" <<<"$h")"$'\n'
done < <(find "$ROOT/scripts" "$ROOT/hooks" "$ROOT/shell" -type f \( -name '*.sh' -o -name '*.zsh' -o -perm -u+x \) 2>/dev/null)
while IFS= read -r f; do
  h="$(awk '/^[[:space:]]*```/ { fence = !fence; next } fence { print FNR ":" $0 }' "$f" | grep -E "$RE" || true)"
  [ -z "$h" ] || HITS="$HITS$(sed "s|^|${f#$ROOT/}:|" <<<"$h")"$'\n'
done < <(find "$ROOT/skills" "$ROOT/references" -name '*.md' 2>/dev/null; echo "$ROOT/README.md")
# fermata reads no PR at all (it shows the state files; test-fermata-frontend.sh), so no Rust
# source runs gh as a program. (Its example ticket adapter, examples/ticket-info.sh, is a user's
# own adapter, not a PR read.)
RS='(run_cmd|Command::new)\([[:space:]]*"gh"'
_eq "the Rust pattern catches a call" "$(printf '%s\n' 'run_cmd("gh", &a, None)' 'Command::new("gh")' 'bin.join("gh")' | grep -cE "$RS")" "2"
if [ -d "$ROOT/../fermata/src" ]; then
  h="$(grep -rnE "$RS" "$ROOT/../fermata/src" --include='*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' || true)"
  [ -z "$h" ] || HITS="$HITS$(sed "s|^$ROOT/../||" <<<"$h")"$'\n'
fi
if [ -z "$(tr -d '\n' <<<"$HITS")" ]; then _ok "none found"
else
  while IFS= read -r h; do [ -n "$h" ] && _bad "${h%%:*}:$(cut -d: -f2 <<<"$h")" "$(cut -d: -f3- <<<"$h" | sed -E 's/^[[:space:]]+//') — go through scripts/forge.sh"; done <<<"$HITS"
fi

echo
echo "passed: $PASS  failed: $FAIL"
[ "$FAIL" -eq 0 ]
