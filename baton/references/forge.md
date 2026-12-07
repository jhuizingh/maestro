# The forge provider interface

A **forge** is where change requests live: GitHub pull requests today, GitLab merge requests
later. baton asks it whether a branch has a PR and whether that PR merged, opens and merges PRs,
reads checks and reviews, and posts a reviewer's review. It does all of that through **one seam**,
`scripts/forge.sh`. `integration.forge` in a context's `context.yaml` selects the backend that
answers, and that selection is the only place in baton that knows which forge it is.

This file is the contract: the verb set, the shapes that cross the seam, and what a new backend
has to implement. Read it before adding a verb, a backend, or a caller. It is the same shape as the
tracker seam ([tracker.md](./tracker.md)) and the agent seam ([agent.md](./agent.md)), on purpose.

```
  skills, scripts (merge-state, review-state, pr-review, home-requests, rename-branch, …)
          │
          │  forge.sh <verb> …                  ← the only thing callers may use
          ▼
  scripts/forge.sh                             ← dispatch: reads integration.forge (default github)
          │
          ├─ scripts/forge/github.sh            ← implemented (gh)
          └─ scripts/forge/gitlab.sh            ← planned (glab; docs/workflow-state-model.md, W5)
```

## Why a seam at all

`gh` was called directly from about ten skills and scripts. That is the `bd` situation from before
`tracker.sh` (see the repo's `CLAUDE.md`), and it had the same two costs: GitHub's vocabulary
(`MERGED`, `statusCheckRollup`, `reviewRequests`, `headRefOid`) leaked into every caller, and a
second forge could not be added without first touching all of them. So the seam lands with only
GitHub behind it: **with `integration.forge: github` (or no `integration` block at all) nothing a
user sees changes.**

**The rule, as for `bd`: no skill or script calls `gh` or `glab`.** Only `scripts/forge/<type>.sh`
does. `scripts/test-forge.sh` enforces it. Two kinds of `gh` mention are not calls and stay:
prose that explains the backend's behaviour, and baton:doctor listing the tools the forge declares.

## Calling it

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
FORGE="$BATON/scripts/forge.sh"
"$FORGE" change-get "$BR" --dir "$PWD"
```

Options accepted before the verb:

| option | meaning |
|---|---|
| `--context <file\|->` | pre-resolved context JSON (`-` reads stdin). Default: run `resolve-context.sh`. An explicit context that is unreadable or not JSON is a usage error. |
| `--type <name>` | override the backend. For tests, and for callers that already know the forge. |

Backend selection, in order: `--type`, then `.integration.forge` from the context, then
**`github`**, so a context with no `integration` block keeps working unchanged. A context that
fails to resolve also gets `github`: every forge verb names its repository explicitly or reads it
from the local clone, so there is no misdirection to guard against.

`forge.sh` exports into the backend:

| variable | value |
|---|---|
| `BATON_FORGE_TYPE` | the selected backend |
| `BATON_FORGE_CONFIG` | the context's block named after the backend, as JSON (`.github` for github, `.gitlab` for gitlab; `{}` with none). A backend reads **its own** keys from it (`github.host`), so the dispatcher never learns them. |
| `BATON_ROOT` | the baton directory `forge.sh` itself runs from |

### Exit status

| code | meaning |
|---|---|
| 0 | the verb succeeded |
| 1 | usage error, unknown verb, unreadable context, missing backend, or the forge rejected a write |
| 3 | **not found**: no such change request (no PR for this branch, no PR with this number) |
| 4 | **unsupported**: this backend does not implement this verb |
| 5 | **unreachable**: the forge could not be asked (not logged in, offline, rate-limited, an answer that was not JSON). The reason is the last line on stderr. |
| 6 | **no tool**: the backend's command-line tool (`gh`) is not installed |

3, 5 and 6 are separated from 1 because the callers that read the forge degrade instead of
failing: merge-state.sh falls back to git ancestry, review-state.sh answers `unknown`, pr-review.sh
`rank` marks one PR unreadable. Collapsing "this branch has no PR" into "GitHub could not be
asked" is exactly the mistake merge-state.sh's `GH_STATUS` (`no-pr` vs `error` vs `unavailable`)
exists to avoid, so the seam keeps all three apart.

## Naming things on the forge

**A repository** is the forge's own path for it: `OWNER/REPO` on github.com,
`HOST/OWNER/REPO` on any other host (GitHub Enterprise; a GitLab group path later). Callers treat
it as an opaque string they got from `repo-resolve` or `url-parse`, compare it case-insensitively,
and hand it back through `--repo`.

**A change selector** is one of: a number (`412`), a URL, or a branch name. A branch is looked up
as "the change whose head is this branch" in `--repo`; `OWNER:branch` names a fork's branch. Every
change verb takes `--repo <repo>`, and `--dir <path>` (default: the working directory) as the local
clone to resolve a repo from when `--repo` is absent. That resolution is `repo-resolve`'s, never
the tool's own guess, and it adds the fork owner to a branch selector when the clone's PRs go
upstream (`head_owner`), so a skill can say `forge.sh change-get "$BR"` and mean this clone's PR.
A clone with no forge-shaped remote leaves the tool to guess, as before the seam.

## The verb set

JSON on stdout unless noted.

### Repositories and identity

| verb | returns |
|---|---|
| `repo-resolve [--dir <path>]` | `{repo, remote, origin_repo, head_owner}`: which repository holds this clone's change requests, and the remote it came from. On GitHub: the remote `gh repo set-default` chose (`remote.<r>.gh-resolved`), else `origin`, read from the raw remote URL so an `insteadOf` rewrite can't hide it. `repo` is `""` when no remote is forge-shaped (callers then leave it out and let the tool guess, the old behaviour). `head_owner` is set when `repo` is not origin's own (a fork whose PRs go upstream): a branch selector must then be `head_owner:branch`. |
| `url-parse <url>` | `{repo, number}` for a change URL. Exit 3 when it is not one. Pure: no network. |
| `repo-resolve --owner <o> --name <n>` | `{repo, …}`: the repository a context names (`github.owner` plus a repo name) rather than a clone, with the backend's host applied (`github.host`). |
| `whoami` | `{login}`: who the forge's tool is logged in as. |
| `head-ref <number>` | plain text: the git ref on the forge's remote that holds a change's head, also for a fork's change (`refs/pull/<n>/head` on GitHub, `refs/merge-requests/<n>/head` on GitLab). Pure. |
| `repo-create <repo> [--private\|--public] [--clone <dir>]` | `{repo, url}`. Creates the repository; `--clone` clones it to `<dir>`. Private by default. Outward-facing: only after the user's signoff (`baton:new-repo`). |

### Change requests

| verb | returns |
|---|---|
| `change-get <selector> [--with checks,reviews,edits]` | a **change object** (below). Exit 3 when there is none. `--with` adds field groups that cost the forge more to answer. |
| `change-list [--review-requested-me] [--state open\|merged\|closed\|all]` | an array of change objects (base fields), in `--repo`. Default `--state open`. |
| `change-create --title <t> --body <b> [--draft] [--base <branch>] [--head <branch>]` | the new change object. Runs in `--dir`. |
| `change-merge <selector> [--method merge\|squash\|rebase] [--match-head <sha>]` | `{merged: true}`. `--match-head` refuses (exit 1) unless the change's head is still that commit, so a push after a review cannot be merged unreviewed. Default `--method merge`. |
| `change-diff <selector>` | plain text: the change's unified diff. |
| `change-files <selector>` | `[{path, right_lines}]`: each changed file and the line numbers on its new side that a review comment may be anchored to (added and context lines of its diff). `right_lines` is `null` when the forge gives no diff for the file (binary, too large). |
| `change-reviews <selector>` | `[review]`: every submitted review, oldest first (shape below). Pending (unsubmitted) reviews are left out. |
| `change-activity <selector> --since <ISO-8601>` | `[{login, bot, kind, at, state?}]`: what happened on the change after `--since`. `kind` is `comment` (a conversation comment, by its last edit), `inline-comment` (a comment on the diff, by its last edit) or `review` (by its submission, with `state`). Oldest first. |
| `checks-wait <selector>` | blocks until every check on the change has finished, printing the tool's progress. Exit 0 whatever they concluded (3 if there is no such change): read the outcome with `change-get --with checks` afterwards, never from this exit status. |
| `checks-log <selector>` | plain text: the logs of the change's failing checks, for a session to read before fixing them. |
| `review-post <selector> --payload <file\|->` | `{id, url}`. Posts a review from a **review payload** (below). Exit 1 with the forge's message on stderr when it rejects it. Callers go through `pr-review.sh post`, which checks the payload against the change first. |

### Backend metadata

| verb | returns |
|---|---|
| `capabilities` | `{type, verbs:[…], tools:[…]}`. `baton:doctor` checks `tools`; a caller can check `verbs` before an optional one. Must answer with the tool not installed. |

## Shapes crossing the seam

Every enum is lowercase, whatever the forge spells it. A caller that must keep an older output
contract (merge-state.sh's `PR_STATE=MERGED`) maps back at its own edge.

### Change object

```json
{
  "forge": "github", "repo": "jhuizingh/maestro", "number": 412,
  "url": "https://github.com/jhuizingh/maestro/pull/412", "title": "…", "author": "pat",
  "state": "open", "draft": false, "merged_at": null,
  "head": {"ref": "jbh-1-x", "sha": "<40 hex>", "owner": "jhuizingh", "cross_repo": false},
  "base": {"ref": "main"},
  "mergeable": "yes",

  "checks": {"state": "failing", "failing": ["test"], "pending": [],
             "runs": [{"name": "test", "state": "failing", "url": "https://…"}]},

  "review_decision": "review_required",
  "review_requests": ["sam"],
  "latest_reviews": [{"login": "pat", "state": "commented", "submitted_at": "…", "bot": false}],

  "body_edited_at": null, "body_edited_by": null
}
```

| field | values |
|---|---|
| `state` | `open` \| `merged` \| `closed` (closed without merging). GitLab `opened` maps to `open`. |
| `author` | the login that opened it, or `null` when the forge does not say |
| `draft` | boolean. A draft is still `open`. |
| `mergeable` | `yes` \| `no` (conflicts with its base) \| `unknown` (the forge has not worked it out yet) |
| `head.cross_repo` | true when the head lives in another repository (a fork) |

With `--with checks`:

| field | values |
|---|---|
| `checks.state` | `failing` if any check failed, else `pending` if any is still running, else `passing`; `none` when there are no checks |
| `checks.failing` / `checks.pending` | check names. Failed means failure, error, cancelled, timed out or action required. |
| `checks.runs` | `[{name, state, url}]`, one per check, oldest first: its latest run, `state` `passing` \| `failing` \| `pending`, `url` its page (`null` if the forge gives none). A re-run or a cancelled duplicate supersedes the earlier run of the same check, so `failing` and `pending` count only latest runs too. |

With `--with reviews`:

| field | values |
|---|---|
| `review_decision` | `approved` \| `changes_requested` \| `review_required` \| `none` (no review policy applies) |
| `review_requests` | logins whose review is requested. Team requests appear as the team's name. |
| `latest_reviews` | each reviewer's latest review (shape below) |

With `--with edits`: `body_edited_at` / `body_edited_by`, when the description was last edited and
by whom (`null` if never).

### Review

```json
{"login": "pat", "state": "approved", "submitted_at": "2026-12-03T18:08:41Z",
 "commit_id": "<40 hex>", "bot": false}
```

`commit_id` is the head the review was made on, or `null` when the forge did not say (on GitHub,
`change-reviews` gives it and `latest_reviews` does not).

`state` is `approved` \| `changes_requested` \| `commented` \| `dismissed`. `bot` is true for the
forge's bot accounts (on GitHub: a `Bot` user, a login ending in `[bot]`, `github-actions`,
`Copilot`), so callers that count human activity need no forge-specific rule.

### Review payload

```json
{"commit_id": "<40 hex>", "event": "approve", "body": "…",
 "comments": [{"path": "src/a.sh", "line": 65, "body": "…", "start_line": 60}]}
```

`event` is `approve` \| `request_changes` \| `comment`. Comments anchor on the new side of the
diff (`line`, and `start_line` for a range). Anything else in the object is ignored.

## Who calls what

| caller | verbs |
|---|---|
| `merge-state.sh` | `repo-resolve`, `change-get [--with checks]` |
| `review-state.sh` | `url-parse`, `change-reviews`, `whoami` |
| `pr-review.sh` | `url-parse`, `repo-resolve`, `change-get [--with reviews\|edits]`, `change-reviews`, `head-ref`, `change-activity`, `change-files`, `whoami`, `review-post` |
| `home-requests.sh` | `change-get --with checks`, `change-merge --match-head` |
| `rename-branch.sh` | through `merge-state.sh` |
| `baton:pr` | `change-get`, `change-create` |
| `baton:finish` | `checks-wait`, `checks-log`, `change-merge` |
| `baton:requests` | `change-diff` |
| `baton:new-repo` | `repo-create` |
| `baton:session-start` (status) | `change-list --review-requested-me` |
| `baton:doctor` | `capabilities` |
| `state.sh refresh` | `change-get <url\|number> --with checks,reviews` for each branch with a change request, `repo-resolve --owner --name` when the branch has no worktree here; and, through `pr-review.sh rank` for the `pr-review` tasks, the verbs `pr-review.sh` uses |
| fermata and any other frontend | **none**: change requests, checks and reviews come from the state directory (`state.md`), refreshed through `frontend.sh refresh` |

## Writing a backend

A backend is `scripts/forge/<type>.sh`, run (not sourced) as `bash <backend> <verb> [args…]` with
the variables above exported. It:

1. implements every verb in the table, or exits 4 for one it cannot;
2. maps its forge's vocabulary into the shapes above, every enum lowercase, and never lets a
   forge-specific field through (no `statusCheckRollup`, no `iid`);
3. exits 3, 5 and 6 as defined: 3 only for "the forge answered, and there is no such change";
4. answers `capabilities` without its tool installed;
5. reads its own settings from `BATON_FORGE_CONFIG`, and adds them to `context.schema.json` under
   its own block;
6. is added to the `integration.forge` enum in `context.schema.json`, and to
   `scripts/test-forge.sh`.

### On paper: `gitlab`

`glab mr view <selector> -F json` answers `change-get`: `state` `opened`/`merged`/`closed`,
`draft`, `source_branch`/`target_branch`, `sha`, `merge_status` (`can_be_merged` → `yes`,
`cannot_be_merged` → `no`, otherwise `unknown`). Checks are the head pipeline's jobs. Approvals map
to `review_decision` (`approved` when the approval rule is met, else `review_required`). `head-ref`
is `refs/merge-requests/<n>/head`, and a repository is the project's full path, which may hold
subgroups (`group/sub/project`), so callers must never split a repo on `/`.
