---
description: Finish a task — pre-finish hooks, acceptance criteria, a documentation pass, close the leaf bead, post-finish hooks, and the optional retrospective folded back into this context's guidance. If the PR isn't merged, checks its CI and flags failing or pending checks before offering to fix them or proceed; an `autonomous-safe` leaf instead waits for green checks and merges (never over red). Never deletes the directory it runs in; once merged it labels the leaf `ready-for-worktree-delete` (plus `keep-task-open` when left open on purpose) for a later `baton:cleanup-worktrees`. Work with nothing to merge is labelled `no-pr-needed`. A `pr-review` leaf is closed on the reviewer's say-so, with no doc pass or PR actions.
argument-hint: "[bead-id]"
allowed-tools: Bash(*), Read, Edit
---

## baton:finish

### Step 1 — Resolve context + the leaf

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
FORGE="$BATON/scripts/forge.sh"   # the forge seam (references/forge.md): never call gh directly
WS="$(jq -r '._workspace' <<<"$CTX")"
GUIDE="$WS/$(jq -r '.guidance // "guidance.md"' <<<"$CTX")"
```

`LEAF` = the skill's argument if one was given; else ask the identity seam what this worktree is:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
IDENT="$BATON/scripts/task-identity.sh"
ID="$("$IDENT" --worktree "$PWD" --format env)" || ID=""   # capture first, then eval
eval "$ID"          # LEAF SLUG BR DIR SESSION_NAME SESSION_TITLE IDENTITY_SOURCE
```

That reads the identity carrier `baton:start` wrote into this worktree, falling back to the
legacy `<leaf>-<slug>` directory/branch shape for worktrees created before 0.5.0. **Never read a
bead id out of the branch name yourself** — `naming.branch` makes the branch free-form, so
`DOT-1234/some-description` may carry no id at all. If the helper resolves nothing and no
argument was given, ask.

`tracker.sh` is the one seam to the task tracker — `task_tracking.type` picks the backend behind
it, and it pins the tracker location per call, so nothing here needs `BEADS_DIR` and no step
below knows whether the answer came from beads. Never call `bd` directly; the verb set is
documented in `../../references/tracker.md`.

```bash
BEAD="$("$TRK" get "$LEAF")" || BEAD=""     # bare JSON object; exit 3 = no such task here
```

Read `$GUIDE` and honor it.

Keep `BR="$(git rev-parse --abbrev-ref HEAD)"` only where a git ref is wanted — `forge.sh`'s
`change-get`/`checks-wait`/`change-merge` and `merge-state.sh` all take the branch as a name and
never parse it.

Check the bead's labels for `autonomous-safe` (`jq -r '.labels[]' <<<"$BEAD"`;
`AUTONOMOUS=yes`/`no`). This changes Step 3 and
Step 7 below — everywhere else in this skill behaves the same regardless. It never changes the
hard gates: a failing `pre_finish` hook or red CI still stops the flow for a human, autonomous or
not. Never add the label yourself to get past a confirmation. Only the user in this session can
direct it, and the grant carries its provenance note — see
[Autonomous-safe tasks](../../README.md#autonomous-safe-tasks).

**A review task takes its own path.** If `$TASK_KIND` is `review`, or the bead carries the
`pr-review` label, follow [Closing a review](#closing-a-review) below **instead of Steps 2–7**,
then Step 8. A prose request in the session to close the review ("done with this one", "close
the review") means the same as running this skill, and is handled the same way.

### Step 2 — Run worker.pre_finish hooks

Run each action in `hooks.worker.pre_finish` (e.g. `npm test`, lint, build). If any fails, stop
and report — don't close the bead over a failing gate unless the user overrides.

### Step 3 — Verify acceptance criteria

List the bead's acceptance criteria and their status. **Same-session shortcut:** if this session
already implemented and verified them, state which and how (one line each) and ask a single
confirmation rather than re-checking each — unless `AUTONOMOUS=yes`, in which case state them and
proceed without waiting for that confirmation (there's no human expected to be watching this
session). If any are unmet, list them and ask how to proceed — do not silently implement; this
applies even when `AUTONOMOUS=yes`, since unmet acceptance criteria are a real blocker, not a
confirmation gate.

**A criterion that waits on the user doing something** — a post-deploy check they have to
trigger (trigger the job so its logs show the change, restart the device, try the change on a phone) —
is unmet for now, not deferred. Before you stop, declare it, so every reader shows what you are
waiting for and the merged PR's `waiting-on-review` is not left behind
([declared-state.md](../../references/declared-state.md), "Keeping it current"):

```bash
"$TRK" state "$LEAF" waiting-on-action --on "<the action, worded for the user>" --by session
```

Tell the user the same action in plain text and end the turn. When they say it's done, declare
`working`, verify the criterion, and carry on from this step. A write that fails is reported and
does not stop the skill; a backend without the verb (exit 4) is skipped silently.

One valid answer to "how to proceed" is that this worktree's work is genuinely done and merged,
but one or more criteria are *deliberately deferred* rather than blocked — e.g. a criterion that
can't be verified until more time/data has elapsed. In that case the bead should stay open for
the follow-up, not be closed and not be treated as stuck. When the user confirms that reading (or
states it up front), set `LEFT_OPEN=yes` and carry it into Steps 5 and 7 below: Step 5 skips
closing the bead, and Step 7 applies the `keep-task-open` label instead.

**Parking needs a reason.** With `LEFT_OPEN=yes`, also settle what the task is waiting on:

- **`WAITING_ON`** (required): a short phrase naming what has to happen before the task can
  close, e.g. "a 7-day check of the nightly backup" or "the vendor's fix in their next release".
- **`UNTIL`** (optional): the ISO date (`YYYY-MM-DD`) by which to look again. The registry
  refuses any other shape.

Take both from the user, or from what they already said. Step 7 writes them into this branch's
registry entry next to `keep_task_open` and appends the note `WAITING (until <date>): <reason>`
(just `WAITING: <reason>` with no date). `baton:status` and the session-start `status` step read
them back, and flag the task as **overdue** once `UNTIL` has passed. Before 0.17.0 the reason was
never recorded: parked tasks piled up with no way to tell what each was waiting for, and a dated
check sat three days past due with nothing flagging it.

When `AUTONOMOUS=yes`, or no human is watching this run, a reason is still required. Take it only
from what the acceptance criteria, the bead or this session's user actually say. **If no reason
can be found there, don't park, and don't make one up:** leave `LEFT_OPEN` unset, stop as for an
unmet criterion (the bead stays open, unlabelled), and report that the task needs parking with a
reason a human supplies.

### Step 4 — Documentation pass

Follow the shared procedure in `../../references/doc-check.md` (resolve relative to
the baton root `$BATON` — `../../references/locating-baton.md` shows how it is found).
This is a backstop — if `baton:pr` already
ran for this task's PR, its own documentation pass (its Step 4) likely already caught anything
worth catching, so expect this to often find nothing new. It still matters for tasks that skipped
`baton:pr`, or where something changed after the PR opened.

If the PR is already merged, "same PR" isn't an option — offer a new PR now, or filing a backlog
item, instead.

### Step 5 — Close the leaf (unless intentionally left open)

If `LEFT_OPEN=yes` from Step 3, skip this step entirely — do not close the bead. The
`keep-task-open` label applied in Step 7 is what communicates "this worktree is done, the open
bead is intentional" in its place.

Otherwise, clear the declared state, then close:

```bash
# Settle the declared state first: a closed task refuses a state write (exit 5) without --force,
# so a `waiting-on-review` left from the PR would otherwise outlive the close.
SERR="$("$TRK" state "$LEAF" clear 2>&1 >/dev/null)"; SRC=$?
[ "$SRC" -eq 0 ] || [ "$SRC" -eq 4 ] || { [ -n "$SERR" ] && printf '%s\n' "$SERR" >&2
  echo "baton:finish: could not clear the declared state of $LEAF (carrying on)"; }
"$TRK" close "$LEAF" --reason "<one-line summary of what was done>"
```

The clear is best-effort, like every declared-state write here: a failure is reported and the
close goes ahead; a backend without the verb (exit 4) is skipped silently. If the leaf turns out
to be closed already and still carries a state (exit 5), settle it with
`"$TRK" state "$LEAF" clear --force`.

If the work produced no commits — it happened against a live system, in a dashboard, or anywhere
else outside this repo — **say so in the close reason**, along with where it did land. That
sentence is the only durable record that the empty branch is finished rather than abandoned, and
Step 7 below reads the same conclusion to decide whether to apply `no-pr-needed`.

If a `parent` exists and this was its last open child, note that the parent is now unblocked /
can close (respect any `all-children` gate).

Then record the step in the state directory (`../../references/state.md`), whether the bead was
closed or left open. Never fatal, and silent without the `baton-hook` binary:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
CNAME="$(jq -r .name <<<"$CTX")"
"$BATON/hooks/run" state write --context "$CNAME" --leaf "$LEAF" --no-create \
  --step finish --detail "<closed | left open>: <the one-line summary>" >/dev/null \
  || echo "baton:finish: could not write the state directory (carrying on)"
```

### Step 6 — Run post_finish hooks

Run each action in `hooks.worker.post_finish` (from `$CTX`).

### Step 7 — Signal readiness for cleanup (do NOT delete your own cwd)

A worktree can never remove itself — a session cannot delete the directory it's running in, and
per explicit correction, it must not try even when the harness would technically survive it
(cwd disappearing out from under a live session). Removal always happens from a *different*
session, later. This step is about signaling "I'm done", not removing anything.

Three labels communicate different things here, and `baton:cleanup-worktrees` reads all of them:
- `ready-for-worktree-delete` — this worktree/branch has no more work to do; safe to remove.
- `keep-task-open` — the bead is being left open on purpose (Step 3/5 concluded `LEFT_OPEN=yes`):
  more work is coming (e.g. a follow-up criterion needs elapsed time/data), so its open status is
  not an anomaly. Only ever applied alongside `ready-for-worktree-delete` — a bead is
  "intentionally still open" only in the context of a worktree that's already done; on its own it
  means nothing.
- `no-pr-needed` — this task deliberately produced **nothing to merge**, so cleanup should stop
  waiting for `merged=yes`. Also only ever applied alongside `ready-for-worktree-delete`. The
  exact condition is below; the short version is that you assert it, git doesn't infer it.

If you're running from **outside** the worktree for `$LEAF` and its branch is already merged +
clean, you may just offer to remove it now (same logic as `baton:cleanup-worktrees`) and skip the rest of
this step.

Otherwise, check whether `$LEAF`'s branch is merged, using the shared helper — the same one
`baton:resume` (Step 4) and `baton:cleanup-worktrees` (Step 3) call, so all three read the same
evidence and a fix to the ladder lands once:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
MS="$BATON/scripts/merge-state.sh"
BR="$(git rev-parse --abbrev-ref HEAD)"
M="$("$MS" --branch "$BR" --checks --format env)" || M=""
eval "$M"   # MERGED MERGE_SIGNAL GH_STATUS HAS_WORK PR_STATE PR_NUMBER FAILING PENDING
[ -n "${MERGED:-}" ] || { MERGED=no; MERGE_SIGNAL=none; HAS_WORK=unknown; FAILING=; PENDING=; }
```

It fetches, prefers the forge's PR state over git ancestry — `git branch --merged` false-negatives on
squash and rebase merges, since those create a new commit on the target branch that isn't an
ancestor of the feature branch — and falls back to ancestry only when there's no PR (e.g.
`in-place` work mode, or a direct push with no PR at all) or when the forge is unusable. `--checks`
gets the PR's check runs from the same call, so `$FAILING` and `$PENDING` below are already
populated (newline-separated check names; empty when green, or when there's no open PR).
`$MERGE_SIGNAL` says which rung answered — mention it when it isn't `pr`.

- **`MERGED=yes`** (the PR is already in): apply the explicit cleanup signal to the leaf bead —
  ```bash
  "$TRK" update-branch "$LEAF" "$BR" status=merged ready=yes \
         ${LEFT_OPEN:+keep_task_open="$LEFT_OPEN"} \
         ${WAITING_ON:+waiting_on="$WAITING_ON"} ${UNTIL:+until="$UNTIL"}
  "$TRK" label-add "$LEAF" ready-for-worktree-delete
  [ "$LEFT_OPEN" = yes ] && "$TRK" label-add "$LEAF" keep-task-open \
    && "$TRK" note "$LEAF" "WAITING$([ -n "$UNTIL" ] && printf ' (until %s)' "$UNTIL"): $WAITING_ON"
# Declared state (references/declared-state.md): a dated wait, or finished but kept open.
# Best-effort: exit 4 (the backend has no `state` verb) is skipped silently; a real failure is reported.
_state() { SERR="$("$TRK" state "$LEAF" "$@" 2>&1 >/dev/null)"; SRC=$?
  [ "$SRC" -eq 0 ] || [ "$SRC" -eq 4 ] || { [ -n "$SERR" ] && printf '%s\n' "$SERR" >&2
    echo "baton:finish: could not set the declared state of $LEAF (carrying on)"; }; }
if [ "$LEFT_OPEN" = yes ] && [ -n "$UNTIL" ]; then
  _state waiting-until --until "$UNTIL" ${WAITING_ON:+--next} ${WAITING_ON:+"$WAITING_ON"}
elif [ "$LEFT_OPEN" = yes ]; then
  _state done-pending-cleanup ${WAITING_ON:+--why} ${WAITING_ON:+"$WAITING_ON"}
fi
  ```
  **Both writes matter, and they are not redundant.** The registry entry is scoped to *this*
  branch, which is what `baton:cleanup-worktrees` prefers: a task can own several worktrees over
  its life, and a task-level label is visible from all of them, so a finished worktree's label
  used to make a still-active later one look like an anomaly. The task labels are still written
  because they are what `baton:whereami` counts, what a hand inspection reads, and what an older
  baton (or a backend with no registry) falls back to.

  **A left-open leaf also gets a declared state** (`waiting-until` when there is a date, else
  `done-pending-cleanup`), so a dashboard shows why it is still open instead of an unexplained
  open task. The write is best-effort: if it fails, say so and carry on. A backend with no
  `state` verb (exit 4) is skipped silently.

  **If the `update-branch` write fails, say so loudly and do not treat it as cosmetic.** The task
  labels carry the day only while the task owns ONE recorded branch: cleanup falls back to them
  in that case, so a single-worktree task still finishes exactly as it did before 0.8.0. Once the
  task owns several branches they are ambiguous by construction — cleanup refuses to borrow them
  for a branch that recorded nothing (`$LABEL_SCOPE=branch-unrecorded`) — and this worktree will
  come back as unrecorded rather than as ready. Re-run the write, or tell the user it needs doing
  by hand.

  Tell the user: this worktree is flagged `ready-for-worktree-delete`; a later home session
  (`baton:cleanup-worktrees`, or the `cleanup` startup task) will remove the worktree, branch, and
  matching tmux session — this session doesn't touch any of that itself. If `LEFT_OPEN=yes`, also
  say that the bead was left open on purpose and is flagged `keep-task-open`, so cleanup won't
  treat that as an anomaly, and repeat what it is waiting on (and until when).
- **`MERGED=no` and there was never anything to merge**: check this *before* the plain
  `MERGED=no` case below, because the "come back when it merges" advice there is wrong for it —
  no merge is ever coming.

  ```bash
  NOTHING_TO_MERGE=no
  [ "$MERGED" = no ] && [ "$HAS_WORK" = no ] && [ -z "$PR_STATE" ] \
    && [ -z "$(git status --porcelain)" ] && NOTHING_TO_MERGE=yes
  ```

  That shape — no commits of this branch's own, no PR, clean tree — is **ambiguous to git**, and
  deliberately so: `merge-state.sh` cannot tell "the work happened outside the repo" from "nobody
  has started yet", and resolves it toward *not merged* so real work is never stranded. Do not try
  to out-clever it. **You** can tell the difference, because Step 3 just verified the acceptance
  criteria against what actually happened — a never-started branch does not get past Step 3.

  So when `NOTHING_TO_MERGE=yes` and the criteria were met by work that landed somewhere other
  than this branch — a REST API against a live system, a cluster, an external service, a decision
  recorded in the tracker — say so in one line, naming where the work landed, and (unless
  `AUTONOMOUS=yes`) get a yes before labeling. Then:

  ```bash
  "$TRK" update-branch "$LEAF" "$BR" status=no-change ready=yes no_pr_needed=yes \
         ${LEFT_OPEN:+keep_task_open="$LEFT_OPEN"} \
         ${WAITING_ON:+waiting_on="$WAITING_ON"} ${UNTIL:+until="$UNTIL"}
  "$TRK" label-add "$LEAF" ready-for-worktree-delete
  "$TRK" label-add "$LEAF" no-pr-needed
  [ "$LEFT_OPEN" = yes ] && "$TRK" label-add "$LEAF" keep-task-open \
    && "$TRK" note "$LEAF" "WAITING$([ -n "$UNTIL" ] && printf ' (until %s)' "$UNTIL"): $WAITING_ON"
# Declared state (references/declared-state.md): a dated wait, or finished but kept open.
# Best-effort: exit 4 (the backend has no `state` verb) is skipped silently; a real failure is reported.
_state() { SERR="$("$TRK" state "$LEAF" "$@" 2>&1 >/dev/null)"; SRC=$?
  [ "$SRC" -eq 0 ] || [ "$SRC" -eq 4 ] || { [ -n "$SERR" ] && printf '%s\n' "$SERR" >&2
    echo "baton:finish: could not set the declared state of $LEAF (carrying on)"; }; }
if [ "$LEFT_OPEN" = yes ] && [ -n "$UNTIL" ]; then
  _state waiting-until --until "$UNTIL" ${WAITING_ON:+--next} ${WAITING_ON:+"$WAITING_ON"}
elif [ "$LEFT_OPEN" = yes ]; then
  _state done-pending-cleanup ${WAITING_ON:+--why} ${WAITING_ON:+"$WAITING_ON"}
fi
  ```

  `status=no-change` is the registry's name for this shape: a terminal status that is *not*
  `merged`, so nothing downstream has to infer "finished" from an empty branch. It is the same
  assertion `no-pr-needed` makes, recorded against the one branch it is actually true of.

  Tell the user this worktree is flagged `ready-for-worktree-delete` **and** `no-pr-needed`, that
  there is nothing to come back for, and that a later home session's `baton:cleanup-worktrees` will
  remove it. `no-pr-needed` relaxes exactly one of cleanup's cross-checks — the merge — and only
  while git still agrees nothing is outstanding (`has_work=no`, clean tree), so a mistake here
  costs a worktree kept too long, never lost commits. Skip the "come back later" messaging.

  Two cases that look similar and are **not** this one, so don't label them:
  - `HAS_WORK=yes` — there are commits. They need a PR (`baton:pr`) or they are being abandoned;
    either way this is the ordinary `MERGED=no` case below. Labeling here would be flagged as an
    anomaly by cleanup rather than acted on, which is the guard doing its job.
  - A dirty tree — finish the work or commit it first. Uncommitted changes vanish with the
    worktree.

- **`MERGED=no`, with work still to land** (`NOTHING_TO_MERGE=no` — a PR that hasn't merged, or
  commits with no PR yet): do **not** apply any label yet — labeling now would be a false signal. Before telling the user to come back later, always report the open
  PR's check-run status from `$FAILING`/`$PENDING` above — this is the point of this step, not an
  optional extra:

  - If `$FAILING` is non-empty: flag it by name and ask the user how to proceed — (a) investigate
    and fix (`"$FORGE" checks-log "$BR"` prints the failing checks' logs; reproduce, fix, push,
    re-check), or
    (b) merge anyway. "Merge anyway" means: stop blocking on it, tell the user the checks are red
    but merging is their informed call, and continue with the messaging below. **This applies even
    when `AUTONOMOUS=yes`** — a red check is a hard stop regardless of the flag; autonomous-safe
    means skipping the wait for a human's OK on a *green* PR, not authorizing a merge over failing
    checks. Never let a red check pass by silently, autonomous or not.
  - If `$PENDING` is non-empty and `$FAILING` is empty:
    - `AUTONOMOUS=no` (default): note that checks are still running — no need to block, just flag
      it so the user knows to re-check shortly, then fall through to the "come back later"
      messaging below.
    - `AUTONOMOUS=yes`: don't just flag it and wait for the user to come back — actually wait
      here, since no human is expected to be watching this session:
      ```bash
      "$FORGE" checks-wait "$BR"
      ```
      This blocks until every check finishes. When it returns, re-run the `merge-state.sh
      --checks` call above to refresh `$FAILING`/`$PENDING` — its exit status says nothing about
      the outcome. If `$FAILING` is now non-empty, treat it
      exactly as the failing-checks case above (flag + ask — never auto-merge red). Otherwise fall
      through to the green-checks case below, now that checks have actually finished.
  - If both are empty (checks are green, or none are configured):
    - `AUTONOMOUS=no` (default): no extra messaging needed — fall through to the "come back
      later" messaging below.
    - `AUTONOMOUS=yes`: merge now, using the merge-commit strategy (not squash):
      ```bash
      "$FORGE" change-merge "$BR" --method merge
      "$TRK" update-branch "$LEAF" "$BR" status=merged ready=yes \
             ${LEFT_OPEN:+keep_task_open="$LEFT_OPEN"} \
             ${WAITING_ON:+waiting_on="$WAITING_ON"} ${UNTIL:+until="$UNTIL"}
      "$TRK" label-add "$LEAF" ready-for-worktree-delete
      [ "$LEFT_OPEN" = yes ] && "$TRK" label-add "$LEAF" keep-task-open \
        && "$TRK" note "$LEAF" "WAITING$([ -n "$UNTIL" ] && printf ' (until %s)' "$UNTIL"): $WAITING_ON"
    # Declared state (references/declared-state.md): a dated wait, or finished but kept open.
    # Best-effort: exit 4 (the backend has no `state` verb) is skipped silently; a real failure is reported.
    _state() { SERR="$("$TRK" state "$LEAF" "$@" 2>&1 >/dev/null)"; SRC=$?
      [ "$SRC" -eq 0 ] || [ "$SRC" -eq 4 ] || { [ -n "$SERR" ] && printf '%s\n' "$SERR" >&2
        echo "baton:finish: could not set the declared state of $LEAF (carrying on)"; }; }
    if [ "$LEFT_OPEN" = yes ] && [ -n "$UNTIL" ]; then
      _state waiting-until --until "$UNTIL" ${WAITING_ON:+--next} ${WAITING_ON:+"$WAITING_ON"}
    elif [ "$LEFT_OPEN" = yes ]; then
      _state done-pending-cleanup ${WAITING_ON:+--why} ${WAITING_ON:+"$WAITING_ON"}
    fi
      ```
      Tell the user this leaf was autonomous-safe, checks were green, so the PR was merged
      automatically and the worktree is flagged `ready-for-worktree-delete` (plus `keep-task-open`
      if `LEFT_OPEN=yes`) for the next
      `baton:cleanup-worktrees` pass — same as the `MERGED=yes` case above. Skip the "come back
      later" messaging entirely; there's nothing left to come back for.

  For the `AUTONOMOUS=no` cases above (or if merging failed/was declined), tell the user the
  worktree stays as-is until the PR merges, and that they should come back to *this* session
  (don't close it) and ask to re-check once it has — do not rely on remembering to start a fresh
  session soon after merge; the label is what makes cleanup eventually happen even if that's much
  later.

**Then push the tracker — in every case above,** once, after the last write. Step 5's close is a
tracker write too, so this runs even when Step 7 applied no labels:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TS="$BATON/scripts/tracker-sync.sh"
[ -x "$TS" ] && "$TS" push
```

It never fails `baton:finish`: it exits 0 whatever happens and prints one line only when there is
something to say (no remote configured, or the push failed). Relay that line in the summary. A
cleanup signal that exists only in this machine's tracker is invisible to a home session anywhere
else. See "Keeping a tracker in step with its remote" in `../../references/tracker.md`.

### Closing a review

A review task (`pr-review`) is a worktree on somebody else's PR. **Closing it is the reviewer's
call, and it is always honored**, whether asked through this skill or in prose. The PR's state,
approval, and any judgement about whether the review is "done" play no part. Much of review
closing follows process the agent can't see. The author may have said elsewhere that the
requested changes will take days, and the reviewer doesn't want the worktree sitting on their
machine until then. Do not argue, delay, or second-guess it.

Skip Steps 2–7 entirely: no `pre_finish` gate, no acceptance-criteria check, **no documentation
pass**, and no merge check. Never offer to mark the PR ready, merge it, or comment on it.

**C1 — The one safeguard: work of ours that exists nowhere else.**

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"
BR="$(git rev-parse --abbrev-ref HEAD)"
REG="$("$TRK" list-branches "$LEAF" 2>/dev/null | jq -c --arg b "$BR" '[.[]? | select(.branch == $b)] | last // {}')"
PR_URL="$(jq -r '.pr_url // empty' <<<"$REG")"
RS="$("$BATON/scripts/review-state.sh" --repo "$PWD" ${PR_URL:+--pr-url} ${PR_URL:+"$PR_URL"} --format env)" || RS=""
eval "$RS"   # REVIEW_STATE REVIEW_LOGIN UNPUSHED UNPUSHED_COUNT UPSTREAM REVIEW_DIRTY
[ -n "${REVIEW_STATE:-}" ] || { REVIEW_STATE=unknown; UNPUSHED=unknown; REVIEW_DIRTY=unknown; }
```

If `REVIEW_DIRTY=yes` or `UNPUSHED` is `yes` (or `unknown`), list exactly what is at stake
(`git status --short`, and `git log --oneline @{u}..HEAD` for commits of ours) and ask **once**:

- **push it**: to a branch of our own, never the author's (`git push origin HEAD:<a name of
  ours>`), after committing anything uncommitted. It survives the worktree on the remote.
- **discard it**: the worktree goes, and the work with it.
- **keep the worktree**: the bead still closes; the worktree just isn't flagged for removal.

Whatever the answer, the leaf **is still closed** below. This protects the reviewer's own scratch
work, not the review. When the tree is clean and nothing is unpushed, ask nothing.

**C2 — Close and flag it**, whatever the PR's state (unless the answer to C1 was "keep the
worktree", in which case skip the two readiness writes and say why):

```bash
"$TRK" state "$LEAF" clear >/dev/null 2>&1 || true   # best-effort: a closed task keeps no state
"$TRK" close "$LEAF" --reason "Review closed by the reviewer (our review: $REVIEW_STATE)"
"$TRK" update-branch "$LEAF" "$BR" status=reviewed ready=yes "review_state=$REVIEW_STATE"
"$TRK" label-add "$LEAF" ready-for-worktree-delete
```

`review_state` is our latest effective review, for information only. An approval is not revoked
by a later plain comment, and `unknown` means the forge or the network was unavailable. It never blocks
the close, and nothing downstream decides anything on it. Then run `hooks.worker.post_finish` (with
`TASK_KIND=review` exported, so a context's ticket glue can skip the author's ticket) and push the
tracker with `tracker-sync.sh push` as Step 7 does.

**C3 — Remove the worktree now, if the reviewer wants.** They asked for it to go, so there is no
need to wait for the next cleanup run, but this session cannot delete its own cwd (Step 7). Offer
the one command for them to run from another shell, or leave it to the next
`baton:cleanup-worktrees`. Cleanup removes a closed, labelled, clean review with nothing unpushed
**whatever the PR's state**. It deletes our local `review/…` branch; the author's branch on origin
is untouched.

**Re-review later** is a new leaf: `baton:start --review <PR>` again creates one linked
`relates-to` this one. Reopening the closed leaf is possible but not the default.

Then Step 8, with "Done. `<LEAF>` (review of PR #<n>) closed."

### Step 8 — Retrospective (if enabled)

Print "Done. `<LEAF>` closed." when `LEFT_OPEN` was not set, or "Done. `<LEAF>` left open
(`keep-task-open`)." when it was — throughout this step, substitute whichever applies.

If `AUTONOMOUS=yes`, skip this step — there's no human present to ask, and blocking here would
defeat the point of the flag. Print the appropriate line above (plus the merge outcome from
Step 7) and stop.

Otherwise, if `retro.enabled` is true and `finish` is in `retro.when`, ask:

> Anything in this flow that could have gone better?

- No / nothing → print the appropriate line above and stop.
- Feedback → identify whether it implies a durable preference, a hook, or a config change, and
  **propose the specific edit to this workspace** (append to `$GUIDE`, add a `hooks.*` action, or
  change a `context.yaml` field). Apply only after the user confirms — this is `baton:remember`'s
  write path. Never edit the plugin. Then print the appropriate line above with "; guidance
  updated." appended.
