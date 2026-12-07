# The workflow state model

Where a task stands, as **a phase, a ball and flags**. This is the contract; the design and its
reasoning are in [`docs/workflow-state-model.md`](../../docs/workflow-state-model.md). The
derivation is `baton-state`'s `workflow` module, run as `baton-hook state derive` and wrapped by
[`scripts/workflow-state.sh`](../scripts/workflow-state.sh). `baton:status` renders it.

- **phase**: where the task is in its lifecycle. Exactly one, from a closed set.
- **ball**: who or what has to act next. Exactly one, from a closed set, with an optional `who`
  (a list) and `until` (a date).
- **flags**: problems worth showing whatever the phase is. Zero or more, from a closed set.

A reader shows `phase · ball (who)` with the flags beside it:
`in-review · reviewer (sam)  ⚠ ci-failing`.

## Phases

| phase | means |
|---|---|
| `queued` | the task exists and is meant to be done; no branch or worktree yet |
| `active` | work is underway: a branch or worktree exists, nothing is submitted for integration (a draft change counts as active) |
| `in-review` | submitted for integration: a change request is open and not a draft |
| `landed` | the change reached the default branch, or the task declared it produces none (`no-pr-needed`); the tracker task is still open |
| `done` | the tracker task is closed with nothing left unlanded, or cleanup's verdict says finished (`ready-for-worktree-delete`, cross-checked), including a task left open on purpose with `keep-task-open` |
| `dropped` | closed without landing: the task closed while unmerged work remained on its branch |

Review tasks (reviewing someone else's change, `pr-review`) have their own three:

| phase | means |
|---|---|
| `reviewing` | our review is not submitted, was dismissed, or the author pushed since it |
| `reviewed` | our latest review stands |
| `done` | the review task is closed |

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> active: start
    active --> in_review: submit (change opened / ready for review)
    in_review --> active: changes requested and a session on it · back to draft · closed unmerged
    in_review --> landed: merged
    active --> landed: direct merge · no change needed
    landed --> done: finish (task closed)
    active --> done: closed with nothing to land
    queued --> dropped: closed unstarted
    active --> dropped: closed, abandoned
    in_review --> dropped: change closed unmerged and task closed
    done --> queued: reopened
    dropped --> queued: reopened
    done --> [*]: cleanup removes the worktree
```

## Balls

| ball | means | group |
|---|---|---|
| `agent` | an agent session is working on it | moving |
| `ci` | checks are running | moving |
| `me` | the driver must act (`who` names the driver when known) | needs a person |
| `reviewer` | the people in `who` must review | needs a person |
| `author` | the author of someone else's change must act (review tasks; `who`: the author when known) | blocked |
| `dependency` | the tasks in `who` must finish first | blocked |
| `external` | something outside the system (`who`), optionally `until` a date | blocked |
| `date` | nothing until `until` | parked |
| `nobody` | deliberately parked, or nothing left to do | parked |
| `unknown` | the facts available can't decide | (none: always shown) |

The derived object carries the group as `group`: `moving`, `needs-a-person`, `blocked`, `parked`
or `unknown`.

## Flags

| flag | raised when |
|---|---|
| `stalled` | the ball is `agent` but the task's sessions are known and none is live, or the newest activity is over 3 hours old |
| `session-dead` | a session on the task is `dead` (its process is gone) |
| `ci-failing` | an open change has a failing check |
| `conflicts` | an open change can't merge cleanly (`mergeable: no`) |
| `overdue` | a declared `blocked` or `waiting-until` has an `until` before today |
| `declared-stale` | the declared state contradicts the facts, or a `ready-for-worktree-delete` label is contradicted by the evidence (cleanup's `label-state-mismatch`) |
| `unpushed` | commits of ours exist only on this machine |
| `needs-finish` | merged (or declared `no-pr-needed`) and not finished, 30 minutes after `merged_at`, or at once when that time is unknown |

## The ladder

First match wins; the order is the design. For a normal task:

1. **Finished.** Cleanup's verdict is `confirmed-ready`, or the tracker task is closed and the
   branch merged, carries `no-pr-needed`, or has nothing outstanding (no unmerged commits, no
   uncommitted changes, no open change) → `done`. The ball is `nobody`, except a merged task never
   labeled for cleanup: `me`, with `needs-finish` (`baton:finish` has not run).
2. **Closed with unlanded work** and no open change → `dropped` · `nobody`. (Closed with an open
   change is a contradiction: it falls through, and the notes say so.)
3. **Merged**, or `no-pr-needed` → `landed` · `me`, with `needs-finish`.
4. **A non-draft change is open** → `in-review`. The ball: a failing check → `me` + `ci-failing`;
   else checks pending → `ci`; else by review decision: `changes_requested` → `me`, or `active` ·
   `agent` when a session is working; `review_required` → `reviewer` (`who`: the requested
   reviewers); `approved` → `me`; none → `reviewer` if reviews are requested, else `me`.
5. **Anything on a branch** (a branch exists, git could be read, a draft or a closed change) →
   `active`, else → `queued`. The ball, first match: `unknown` if a `ready-for-worktree-delete`
   label could not be checked (cleanup's verdict missing); `me` for a change closed unmerged; `agent`
   for a working session; `me` for a session waiting on input or permission, or an open decision;
   `dependency` for an open blocker; then the declared state (`working` → `agent`, `waiting-on-me`
   and `waiting-on-action` → `me`, `waiting-on-review` → `reviewer`); then `me` when git was read, else `unknown`.

Then, for every open phase, review tasks included, a **declared parking state** sets the ball:
`blocked` → `external` (`who`: its `on`, `until`), `paused` → `nobody`, `waiting-until` → `date`
(`until`), `waiting-on-action` → `me` (the user has something to do, whatever else is in flight).
A fact outranks it: a working session keeps `agent` and raises `declared-stale`, an open blocker
keeps `dependency`, and `unknown` stays `unknown`. On a review task the author acting outranks
`blocked`, `paused` and `waiting-until` too: when the author pushed since our review, or their
change merged or closed, the ball stays `me` and `declared-stale` is raised. A session that is
idle or waiting at its prompt is not a fact against a declaration: only a working one is, and a
review task's ball is never `agent`.

For a review task: closed or `confirmed-ready` → `done` · `nobody`; the label unreadable →
`reviewing` · `unknown`; the author's change merged or closed → `reviewed` (if our review
stands) or `reviewing`, ball `me` (close the review); the author pushed since our review →
`reviewing` · `me`; our review `CHANGES_REQUESTED` → `reviewed` · `author` (`who`: the
author), shown as waiting on them and grouped with blocked; `APPROVED` or
`COMMENTED` → `reviewed` · `nobody`; `NONE` or `DISMISSED` → `reviewing` · `me`; unreadable →
`reviewing` · `unknown`. The author's commits and merge are never ours: no `landed`, no
`needs-finish`.

### Declared state is input

The declared state ([`declared-state.md`](./declared-state.md)) only ever sets the ball, never
the phase. When it contradicts the facts, the facts win the ball and `declared-stale` is raised:
`waiting-on-review` once the change merged, closed or was approved, or the task landed;
`working` once the task is `landed`, `done` or `dropped`; `done-pending-cleanup` while the task is
`queued`, `active` or `in-review`; any parking state while a session is working.

## Inputs

One JSON object; every field may be left out, and a missing fact is `unknown`, never a guess.
Yes/no facts take `"yes"`, `"no"`, `"unknown"` or a boolean.

```json
{
  "kind": "task",
  "tracker": {"status": "in_progress", "labels": ["repo-maestro"], "assignee": "Pat",
              "declared": {"state": "blocked", "on": "sign-off", "until": "2026-12-10"},
              "blockers": ["ctx-17"], "unblocks": [], "open_decisions": 0},
  "change": {"state": "open", "number": 412, "draft": false, "merged_at": null,
             "mergeable": "yes", "checks": {"failing": [], "pending": ["test"]},
             "review_decision": "review_required", "review_requests": ["sam"]},
  "git": {"branch": "yes", "merged": "no", "has_work": "yes", "dirty": "no", "unpushed": "no"},
  "sessions": [{"status": "working"}],
  "verdict": {"verdict": "not-ready", "reason": ""},
  "review": {"state": "NONE", "pushed_since": "no", "author": "pat"},
  "last_activity": "2026-12-04T11:58:00Z"
}
```

| field | from |
|---|---|
| `tracker` | `tracker.sh get` (`status`, `labels`, `assignee`, the declared `state` as `declared`), `tracker.sh deps` (OPEN `blocks` edges only), open decisions |
| `change` | the forge seam's change object (`forge.sh change-get`), same field names and lowercase values; `state` may be empty when only the number is known |
| `git` | `merge-state.sh` (`merged`, `has_work`), `git status` (`dirty`), `review-state.sh` or `@{u}` (`unpushed`); `branch` is yes for a worktree |
| `sessions` | the state directory's `sessions/` for the task, `dead` when the pid is gone. Leave it out when not read: an empty list means "none exist" and makes a declared `working` stalled |
| `verdict` | `cleanup-verdict.sh`, which owns "is this finished", so status and cleanup never disagree |
| `review` | `review-state.sh` or `pr-review.sh rank` (`state`, `pushed_since`, `author`); review tasks only |

### From the state directory

`state refresh` derives every task it writes from the task file and its sessions
(`baton_state::workflow::derive_task`) and stores the result as the file's `workflow`. The file
gives `kind` (or the `pr-review` label), the tracker part (status, labels, assignee, the declared
state, the open decisions), the newest branch entry's change (an open one first), the review
part, the task's sessions, and `last_activity`. Git and cleanup's verdict are not in the file and
stay unknown, so a task with nothing positive known has ball `unknown` there; `baton:status`,
which reads git, can say more.

## Output

```json
{
  "phase": "in-review", "ball": "ci", "who": [], "until": null, "flags": [],
  "group": "moving", "headline": "in-review · ci",
  "reason": "PR #412 is open and 1 check(s) are still running: test",
  "next": "wait for the checks; baton:finish once they are green (…)",
  "notes": ["1 open blocker(s) on this bead (ctx-17) — not what decides the state here, but still open"],
  "compat": {"state": "waiting-on-ci", "label": "waiting on CI"}
}
```

`phase`, `ball`, `who`, `until` and `flags` are what the state directory's `workflow` envelope
stores ([`state.md`](./state.md)). `reason`, `next` and `notes` are prose for a reader; `notes`
keeps every signal that lost the headline, contradicted another or was missing.

## The compatibility rendering

`compat.state` is the single token `scripts/task-state.sh` returned before this model, from the
same inputs and the same ladder as before: `unstarted`, `blocked`, `in-progress`, `waiting-on-ci`,
`waiting-on-human`, `merged-needs-finish`, `done-awaiting-delete`, `done-followups-elsewhere`,
`reviewing`, `unknown`. `task-state.sh` is now a shim that builds the inputs from its old flags and
prints `compat` with the old field names. How the old tokens map:

| old token | phase · ball |
|---|---|
| `unstarted` | `active` · `me` (a worktree exists) |
| `blocked` | `active` · `dependency` |
| `in-progress` | `active` · `me`, `agent` with a working session |
| `waiting-on-ci` | `in-review` · `ci` |
| `waiting-on-human` | `in-review` · `me` or `reviewer`; `active` · `me` for a change closed unmerged |
| `merged-needs-finish` | `landed` · `me` + `needs-finish`; `done` · `me` + `needs-finish` once the task is closed |
| `done-awaiting-delete` | `done` · `nobody` |
| `done-followups-elsewhere` | `done` · `nobody` |
| `reviewing` | `reviewing` or `reviewed`, by our review |
| `unknown` | ball `unknown` |

Two rows differ on purpose: a task closed with unmerged commits was `in-progress` with a
contradiction note, and is now `dropped` (the note stays); and the old ladder ranked a blocker
above commits, while the model lets a working session hold the ball over it.

## Without the binary

The derivation needs the `baton-hook` binary at the plugin's version (`baton:doctor` installs
it). `workflow-state.sh` exits 1 without it; `task-state.sh` answers `unknown` with a `next` that
says to run `baton:doctor`.
