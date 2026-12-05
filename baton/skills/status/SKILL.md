---
description: (Worker session) Report where THIS worktree's task stands — the bead and its acceptance criteria, blockers, PR and check state, and its workflow state: a phase (active, in review, landed, done, dropped; reviewing or reviewed for a review), who has the ball (the agent, CI, you, a reviewer, a dependency, …) and flags such as CI failing or needs finish. Strictly read-only — it fires no hooks, claims nothing, closes nothing, and starts no work — so it is safe to run purely to look around. No-ops cleanly outside a baton worktree.
allowed-tools: Bash(*), Read, Glob, Grep
---

## baton:status

Answer "what is *this* worktree's task, and where does it stand?" and stop.

**This skill is strictly read-only, and that is its entire value.** A report you have to think
twice about running is a report you won't run. So: no `on_resume` (or any other) hooks, no `bd`
writes, no claiming, no closing, no labeling, no branch or worktree changes, and no routing into
`baton:resume` or `baton:finish` — even when the state obviously calls for one. Name the skill to
run next; never run it. Running this twice in a row must leave the machine exactly as it was.

Two things it *does* touch, both deliberate and neither a change to your work: `merge-state.sh`
runs `git fetch origin` (remote-tracking refs only — no local branch, no working tree, no index),
and the forge seam (`forge.sh`) reads the PR from GitHub. Both are what make the answer current rather than stale. If
you want neither, say so and they can be skipped, at the cost of a possibly out-of-date PR state.

It is the read-only sibling of `baton:resume`, which computes much the same picture and then
*acts* on it. Related but distinct: `baton:whereami` answers "which **context** am I in" (config
debugging, not per-task), and `baton:session-start`'s `status` task answers "what should I pick
up next" across the whole context. This one is about the single task this worktree serves.

### Step 1 — Am I in a baton worktree?

```bash
git rev-parse --git-dir >/dev/null 2>&1 || { echo "Not a git repo — nothing to report."; exit 0; }
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
IDENT="$BATON/scripts/task-identity.sh"
ID="$("$IDENT" --worktree "$PWD" --no-backfill --format env)" \
  || { echo "Not a baton worktree — no task to report on."; exit 0; }
eval "$ID"          # capture first: `eval "$(cmd)"` would swallow cmd's exit status
                    # LEAF SLUG BR DIR SESSION_NAME SESSION_TITLE IDENTITY_SOURCE
```

`--worktree` writes nothing unless asked with `--backfill`; `--no-backfill` is the default and
is spelled out here only because writing would violate this skill's one promise. Never add
`--backfill` here.

**Do not parse the branch name yourself**, here or anywhere. `naming.branch` is configurable, so
a branch like `DOT-1234/some-description` carries no bead id at all. If the helper resolves
nothing, this isn't a baton worktree: say so plainly (that is the `not a baton worktree` answer
in the vocabulary below, and it is a normal outcome, not an error) and stop. `$IDENTITY_SOURCE`
says which rung answered — mention it when it wasn't `carrier`, since a `dir`/`branch` answer
means the worktree predates 0.5.0 and has not had a worker session since.

### Step 2 — Resolve context + tracker

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"
CTX="$("$RESOLVER")" || { echo "$CTX"; exit 1; }
TRK="$BATON/scripts/tracker.sh"
```

Read-only means read-only about the tracker too: **do not sync it** (`"$TRK" sync`) here, however
tempting a fresh view is. That's `align`'s job in `baton:session-start`. If the numbers look
stale, say so rather than syncing. Every verb used below is a read.

### Step 3 — Read the task

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"

BEAD="$("$TRK" get "$LEAF" 2>/dev/null)" || BEAD=""
BEAD_FOUND=yes; [ -n "$BEAD" ] || { BEAD_FOUND=no; BEAD='{}'; }
BEAD_STATUS="$(jq -r '.status // "unknown"' <<<"$BEAD" 2>/dev/null)"
[ -n "$BEAD_STATUS" ] || BEAD_STATUS=unknown   # a failed lookup must never read as "open"
LABELS="$(jq -r '.labels // [] | join(" ")' <<<"$BEAD" 2>/dev/null)"

# Open blockers (what this waits on) and open dependents (what waits on this). The scripts take
# only OPEN ids — a closed edge is not a blocker — so filter here, and keep `blocks` edges only:
# a `parent-child` record is a hierarchy, not a gate.
BLOCKERS="$("$TRK" deps "$LEAF" 2>/dev/null \
  | jq -r '.[]? | select(.type=="blocks" and .status!="closed") | .id')"
UNBLOCKS="$("$TRK" deps "$LEAF" --direction up 2>/dev/null \
  | jq -r '.[]? | select(.type=="blocks" and .status!="closed") | .id')"
PARENT="$(jq -r '.parent // empty' <<<"$BEAD" 2>/dev/null)"
```

`get` returns a bare JSON **object** with a fixed field set from every backend, so `.status` and
`.labels` are read directly. It is worth knowing what that normalization absorbs: `bd show --json`
emits a single-element **array**, and a bare `.status` against it makes jq exit 5 — with stderr
discarded the `// "unknown"` default never fires, silently yielding an empty status that reads
like an ordinary open bead. That happened, on every `baton:cleanup-worktrees` run, for as long as
each call site carried its own guard. Now it is absorbed once, in `tracker.sh`.

`BEAD_FOUND=no` means the lookup failed — most often exit 3, the id not existing in this
context's tracker. Don't stop: report everything git can still tell you, and say the leaf id
from the worktree carrier doesn't resolve here (usually the wrong context, or a tracker that
hasn't been pulled). `$BEAD_STATUS` stays `unknown` and the state machine degrades on its own.

#### The branch registry, when this branch has an entry

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
BRR="$BATON/scripts/branch-readiness.sh"
REPO="$(git rev-parse --path-format=absolute --git-common-dir | sed 's#/\.git$##')"   # the member repo this worktree belongs to
REGS="$("$TRK" list-branches "$LEAF" 2>/dev/null)"; [ -n "$REGS" ] || REGS='[]'
RD="$("$BRR" --branch "$BR" --repo "$REPO" --task-labels "$LABELS" --format env <<<"$REGS")" || RD=""
eval "$RD"                          # LABEL_SCOPE LABELS REG_ENTRY REG_FOUND NBR REPO_KEY
[ -n "${LABEL_SCOPE:-}" ] || LABEL_SCOPE=bead   # helper missing (stale cache): task labels, as before 0.8.0
PK="$("$BATON/scripts/parked.sh" --branch "$BR" --format env <<<"$REGS" 2>/dev/null)" || PK=""
eval "$PK"                          # PARKED WAITING_ON UNTIL OVERDUE PARKED_BRANCH PARKED_LINE
[ -n "${PARKED:-}" ] || { PARKED=no; OVERDUE=no; PARKED_LINE=""; }   # helper missing (pre-0.17.0)
```

`parked.sh` reads what this branch's entry says the task is waiting on, if `baton:finish` parked
it (`keep_task_open=yes`): `$PARKED_LINE` is "waiting on X (until D)", and `$OVERDUE=yes` once
that date has passed. Step 7 reports it.

Same rule as `baton:cleanup-worktrees` Step 3 — literally the same script, which is the point:
status and cleanup must never disagree about whether a worktree is finished. Status exists to be
believed without re-deriving it, and a report that called something done when cleanup would not
is worse than no report. Before `branch-readiness.sh` existed the rule was a jq expression pasted
into both skills with an instruction to keep them byte-for-byte identical; they *were* identical,
and identically wrong (matching the registry's repo **name** against the repo's **path**, so the
entry was never found — `jbh-7xb8`). The registry keys `repo` by name; the helper accepts a path
and reduces it, so `$REPO` above is the member repo's directory as git reports it.

The three cases matter, and the middle one is why this is not a two-branch `if`. `baton:start`
records an entry for every worktree it creates, so **an entry existing is not the same question
as readiness having been recorded against this branch** — `record-branch` writes
repo/branch/worktree/created/status and none of the readiness fields. Testing `[ "$REG_FOUND" = yes ]`
alone would therefore suppress the task-label fallback for every worktree baton has created
since 0.8.0, which is precisely the case the fallback is for. And when the task owns several
branches while this one records nothing, the task labels are ambiguous by construction — they
may have been applied for a sibling — so they are deliberately not borrowed
(`branch-unrecorded`), and the worktree is reported as unrecorded rather than as done.

### Step 4 — Ask git and GitHub where the branch stands

The same shared helper `baton:resume` (Step 4), `baton:finish` (Step 7) and
`baton:cleanup-worktrees` (Step 3) use, so all four agree about one branch:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
MS="$BATON/scripts/merge-state.sh"
M="$("$MS" --branch "$BR" ${REVIEW_PR:+--pr} ${REVIEW_PR:+"$REVIEW_PR"} --checks --format env)" || M=""   # capture first, then eval
eval "$M"   # MERGED MERGE_SIGNAL GH_STATUS MERGE_BASE MERGE_BASE_FROM HAS_WORK PR_REPO PR_STATE PR_NUMBER FAILING PENDING
[ -n "${MERGED:-}" ]   || MERGED=unknown     # helper missing (stale cache) — never reads as merged
[ -n "${HAS_WORK:-}" ] || HAS_WORK=unknown   # and never as "nothing outstanding"
DIRTY="$([ -z "$(git status --porcelain)" ] && echo no || echo yes)"

# A review task: the PR is the author's. Ask about OUR review and OUR unpushed work instead.
KIND="${TASK_KIND:-task}"
jq -e '(.labels // []) | index("pr-review")' >/dev/null 2>&1 <<<"$BEAD" && KIND=review
UNPUSHED=unknown; REVIEW_STATE=""
if [ "$KIND" = review ]; then
  PR_URL="$(jq -r '.pr_url // empty' <<<"${REG_ENTRY:-null}" 2>/dev/null)"
  RS="$("$BATON/scripts/review-state.sh" --repo "$PWD" ${PR_URL:+--pr-url} ${PR_URL:+"$PR_URL"} --format env)" || RS=""
  eval "$RS"   # REVIEW_STATE REVIEW_LOGIN UNPUSHED UNPUSHED_COUNT UPSTREAM REVIEW_DIRTY
fi
```

For a review task (`$TASK_KIND=review` from the carrier, or the `pr-review` label),
`merge-state.sh` is asked by PR number (`$REVIEW_PR`): the local `review/<n>-<head>` branch is
not named after the PR's head. `review-state.sh` adds our latest effective review on the PR and
whether the worktree holds commits of ours that exist nowhere else. Both are reads; neither moves
anything.

**Never hand-roll this with `git log main..HEAD`.** An empty range means "already merged" *and*
"nothing done yet" equally — opposite situations wanting opposite reports. The helper separates
them by where the tip sits, prefers the forge's PR state over ancestry (ancestry false-negatives on
squash and rebase merges), and reports which rung answered in `$MERGE_SIGNAL` (`pr` / `ancestry`
/ `none`) and why in `$GH_STATUS`. Say which signal answered whenever it wasn't `pr`, and when
`$MERGE_SIGNAL` is `none` say the merge state is genuinely unknown rather than implying "no".

`--checks` returns the PR's check runs from the same forge call, so `$FAILING` and `$PENDING` cost
nothing extra. Both are empty when there's no open PR.

### Step 5 — Derive the workflow state

Two scripts, in order. `cleanup-verdict.sh` owns "is this finished" (the same rules
`baton:cleanup-worktrees` removes worktrees on, so status can never call something done that
cleanup wouldn't); `workflow-state.sh` takes it with every other fact gathered above and derives
the task's **phase, ball and flags** ([`references/workflow-state.md`](../../references/workflow-state.md)):

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
CV="$BATON/scripts/cleanup-verdict.sh"
V="$("$CV" --labels "$LABELS" --label-scope "${LABEL_SCOPE:-bead}" --state "$BEAD_STATUS" \
           --merged "$MERGED" --has-work "$HAS_WORK" --dirty "$DIRTY" \
           --kind "$KIND" --unpushed "$UNPUSHED" --pr-state "$PR_STATE" --format env)" || V=""
eval "$V"      # VERDICT VERDICT_REASON RELAXED LABELED KEEP_OPEN NO_PR_NEEDED LABEL_SCOPE ...
[ -n "${VERDICT:-}" ] || { VERDICT=unknown; VERDICT_REASON=""; }

# For our own task: commits that exist only here (not on the upstream, or no upstream at all).
if [ "$KIND" = task ]; then
  if git rev-parse -q --verify '@{u}' >/dev/null 2>&1; then
    UNPUSHED=no; [ "$(git rev-list --count '@{u}..HEAD' 2>/dev/null)" = 0 ] || UNPUSHED=yes
  elif [ "$HAS_WORK" = yes ]; then UNPUSHED=yes
  elif [ "$HAS_WORK" = no ]; then UNPUSHED=no
  fi
fi

WF_IN="$(jq -n \
  --arg kind "$KIND" --arg verdict "$VERDICT" --arg vreason "$VERDICT_REASON" \
  --arg status "$BEAD_STATUS" --arg labels "$LABELS" \
  --arg merged "$MERGED" --arg has_work "$HAS_WORK" --arg dirty "$DIRTY" --arg unpushed "$UNPUSHED" \
  --arg pr_state "${PR_STATE:-}" --arg pr_number "${PR_NUMBER:-}" \
  --arg failing "${FAILING:-}" --arg pending "${PENDING:-}" \
  --arg blockers "$BLOCKERS" --arg unblocks "$UNBLOCKS" --arg review "$REVIEW_STATE" \
  --argjson bead "$BEAD" '
  def words: [splits("[[:space:]]+") | select(. != "")];
  {kind: $kind, verdict: {verdict: $verdict, reason: $vreason},
   tracker: {status: $status, labels: ($labels | words), assignee: $bead.assignee,
             declared: $bead.state, blockers: ($blockers | words), unblocks: ($unblocks | words)},
   git: {branch: "yes", merged: $merged, has_work: $has_work, dirty: $dirty, unpushed: $unpushed},
   change: (if $pr_state == "" and $pr_number == "" then null else
            {state: ($pr_state | ascii_downcase), number: ($pr_number | tonumber? // null),
             checks: {failing: ($failing | words), pending: ($pending | words)}} end),
   review: {state: $review}}')" || WF_IN='{}'

WF="$("$BATON/scripts/workflow-state.sh" --format env <<<"$WF_IN")" || WF=""
eval "$WF"     # WORKFLOW_PHASE WORKFLOW_BALL WORKFLOW_GROUP WORKFLOW_HEADLINE WORKFLOW_WHO
               # WORKFLOW_UNTIL WORKFLOW_FLAGS STATE STATE_LABEL STATE_REASON STATE_NEXT STATE_NOTES
[ -n "${WORKFLOW_PHASE:-}" ] || { WORKFLOW_HEADLINE="unknown"; WORKFLOW_FLAGS=""; STATE=unknown; STATE_LABEL=unknown
  STATE_REASON="the workflow derivation is unavailable: the baton-hook binary is missing or older than the plugin"
  STATE_NEXT="run baton:doctor to install or update baton-hook, then re-run"; STATE_NOTES=""; }
```

The tracker's declared state (`$BEAD`'s `state`) goes in as an input: it sets the ball (`paused`,
`blocked on X`, `waiting until D`) and is flagged `declared-stale` when the facts contradict it.
Sessions are left out here, so the ball never claims an agent is or isn't working.

**Report the derived state as computed. Do not talk yourself into a different one.** The whole
point of putting the ladder in code is that the two shapes git cannot tell apart — a fresh
worktree and a task whose work deliberately landed outside git — stop being decided by whoever is
reading the output today.

`$WORKFLOW_HEADLINE` is the answer: `phase · ball (who)  ⚠ flags`.

| phase | means | typical next step |
|---|---|---|
| `active` | a worktree exists and nothing is submitted (a draft PR counts) | keep going, then `baton:pr` |
| `in-review` | a PR is open | by the ball: `ci` wait; `reviewer` wait on the names; `me` merge, or fix what's red |
| `landed` | merged (or `no-pr-needed`), task still open | `baton:finish` |
| `done` | closed, or finished and flagged `ready-for-worktree-delete` | nothing — a later `baton:cleanup-worktrees` removes it (ball `me` + `needs-finish`: run `baton:finish` to flag it) |
| `dropped` | closed with unmerged work on the branch | decide whether the branch goes |
| `reviewing` / `reviewed` | a review of somebody else's PR (`pr-review`): ours is due, or it stands | carry on, or `baton:finish` closes it whenever the reviewer likes |
| *not a baton worktree* | Step 1 resolved no leaf — reported there | — |

The ball says who acts (`agent`, `ci`, `me`, `reviewer`, `author`, `dependency`, `external`,
`date`, `nobody`, or `unknown` when the signals couldn't decide, usually fixed by `baton:doctor`).
**Show every flag**: `ci-failing` (lead with the failing check names from `$STATE_REASON`, never
let it be buried), `conflicts`, `needs-finish`, `overdue`, `declared-stale`, `unpushed`.

`$STATE` is the older single token (`unstarted`, `in-progress`, `waiting-on-ci`,
`waiting-on-human`, `merged-needs-finish`, …), kept for anything that still reads it;
`$STATE_LABEL` is its phrase. `$STATE_REASON`, `$STATE_NEXT` and `$STATE_NOTES` are the prose
for both.

### Step 6 — Assess the acceptance criteria

(Skip this for a review task: it has no acceptance criteria of ours, and the review's judgement is
the reviewer's. Report the derived state and the PR instead.)

List the bead's acceptance criteria and mark each one **met / unmet / can't tell** against what's
actually in the worktree — read the diff (`git diff "$MERGE_BASE"...HEAD --stat`, then the files
that matter), the tests, the docs. This is the one judgment call in the skill; everything else is
assembled from signals.

Two rules, both from the read-only contract:
- **`can't tell` is a real answer.** A criterion like "firmware flashed and confirmed working" or
  "confirmed in real use" cannot be checked from a diff. Say so; don't infer it from the code
  looking right, and don't quietly drop it.
- **Never act on an unmet criterion here.** Not even a one-line fix, and not even when the fix is
  obvious. Report it and name `baton:resume` as the way to pick the work up.

If `$BEAD_STATUS` is `unknown` (Step 3 couldn't read the bead), skip this step and say why.

### Step 7 — Render

One compact report. Suggested shape — adapt it, but keep the state on its own line near the top,
and keep the reason next to it so the answer is never a bare word:

```
jbh-sca — Add a read-only baton:status skill for the current worktree's task
State:  active · me  ⚠ unpushed  (in progress) — commits on this branch that the base does not have; no PR yet
Bead:   in_progress · labels: baton, repo-maestro · worktree jbh-sca-baton-status-skill (carrier)

Acceptance criteria
  ✅ reports bead id + title, criteria, blockers, PR/check state, one overall state
  ✅ identity comes from task-identity.sh; no branch parsing
  ❔ verifiably read-only — asserted by construction; not yet exercised twice on a live worktree

Blockers:  none            Unblocks:  none
PR:        none yet        Branch:    3 commits ahead of origin/main (signal: ancestry, gh: no-pr)
Next:      keep going; run baton:pr once the acceptance criteria are met
```

Then, always:
- Say which readiness family answered when `$LABEL_SCOPE` is `branch` — "readiness read from
  this branch's registry entry" — and, when it is `bead` on a worktree created since 0.8.0, that
  no registry entry exists for this branch so the task's labels were used. It is one line, and it
  is the difference between "this branch was declared done" and "this task was, possibly by
  different work".
- When `$PARKED` is `yes`, print `Parked:  $PARKED_LINE` under the state line. When `$OVERDUE`
  is `yes`, say so in the headline as well ("overdue: waiting on X since D"): the date the worker
  set to look again has passed, and that needs a person. A parked entry with no reason predates
  0.17.0; say "no reason recorded".
- Print every line of `$STATE_NOTES`. They exist because a signal lost the headline (an open
  blocker under an open PR), or contradicted another (a `ready-for-worktree-delete` label on an
  unmerged branch), or was missing entirely. None of that is noise; the notes are where this
  report earns its keep over a glance at `git status`.
- Close with `$STATE_NEXT` as a *suggestion*, and stop. Do not run it, and do not offer to run it
  as this skill — if the user wants the action, they'll invoke `baton:resume`, `baton:pr`,
  `baton:finish` or `baton:cleanup-worktrees` themselves.
