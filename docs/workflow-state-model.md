# Design: baton's workflow state model

Task `jbh-q700` (split out of [the kiro plan](./kiro-agent-plan.md), §4.1). Written 2026-12-02.
Status: W1 (the contract and the derivation) and W2 (the forge seam) have landed; the contract is
[`baton/references/workflow-state.md`](../baton/references/workflow-state.md), which wins where
the two differ.

baton started as a one-person loop: one tracker, GitHub PRs, and a person who is also the
reviewer. It now runs with other people's trackers, other people reviewing, other people's PRs to
review, and agents other than Claude Code. This doc defines **one closed set of workflow states**
for a normal task, says which facts each is derived from (the tracker, the pull or merge request,
the agent session, and what someone declared), and makes **PRs optional**.

## The problem: four vocabularies, no model

baton already has four notions of "state". Each is reasonable on its own, but nothing says how
they relate:

| vocabulary | values | source | weakness |
|---|---|---|---|
| tracker `status` | `open`, `in_progress`, `blocked`, `closed` | the tracker | coarse; says nothing about the code |
| declared state ([`declared-state.md`](../baton/references/declared-state.md)) | `waiting-on-me`, `waiting-on-action`, `working`, `waiting-on-review`, `blocked`, `paused`, `waiting-until`, `done-pending-cleanup` | written by skills and sessions | a claim, which goes stale |
| derived task state ([`task-state.sh`](../baton/scripts/task-state.sh)) | `unstarted`, `blocked`, `in-progress`, `waiting-on-ci`, `waiting-on-human`, `merged-needs-finish`, `done-awaiting-delete`, `done-followups-elsewhere`, `reviewing`, `unknown` | computed for one worktree by `baton:status` | mixes *where* the task is with *who must act*; GitHub-only; never stored |
| session status | `working`, `idle`, `waiting`, `dead` | baton's state directory ([`state.md`](../baton/references/state.md)), written by `baton-hook` for each agent | the agent, not the task |

The derived state comes closest to a model, but it has one axis doing two jobs:
`waiting-on-ci` and `waiting-on-human` are the same lifecycle position with different people to
wait for. That doesn't scale to "waiting on a named reviewer" or "waiting on the agent", and a
task without a PR has no way to say where it is.

## The model: two axes and flags

Every task's workflow state is **a phase, a ball, and flags**:

- **phase**: where the task is in its lifecycle. There is exactly one phase, from a closed set, and
  it mostly moves forward.
- **ball**: who or what has to act next. There is exactly one ball, from a closed set, with an
  optional `who`.
- **flags**: problems worth showing whatever the phase is. There are zero or more, from a closed
  set.

A reader shows `phase · ball` and lists the flags beside them, for example
`in-review · reviewer (pat)  ⚠ ci-failing`.

### Phases

| phase | means | entered by |
|---|---|---|
| `queued` | the task exists and is meant to be done; no branch or worktree yet | the task is created or reopened |
| `active` | work is underway: a branch or worktree exists, and nothing has been submitted for integration | `baton:start`, or an `in-review` task getting changes requested |
| `in-review` | submitted for integration and waiting for it: a PR/MR is open and not a draft (`pull-request` mode), or a local review gate is waiting (`direct` mode with `review: self`) | `baton:pr` / the integrate step |
| `landed` | the change reached the default branch, or the task declared it produces no change; the tracker task is still open | a merge (by anyone), a direct merge, or `no-pr-needed` |
| `done` | the tracker task is closed; only local cleanup may be left | `baton:finish`, or someone closing the task |
| `dropped` | closed without landing: abandoned, a duplicate, or superseded | a closed task with no merge; a PR closed unmerged and then the task closed |

`queued → active → in-review → landed → done` is the normal path. A task in `pull-request` mode
passes through every phase. In `direct` mode it skips `in-review` unless a review gate is
configured, and in `none` mode it goes `active → landed`. The back-edges are part of the design:

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> active: start
    active --> in_review: submit (PR opened / ready for review)
    in_review --> active: changes requested · PR back to draft · PR closed unmerged
    in_review --> landed: merged
    active --> landed: direct merge · no change needed
    landed --> done: finish (task closed)
    active --> done: closed with nothing to land
    queued --> dropped: closed unstarted
    active --> dropped: closed, abandoned
    in_review --> dropped: PR closed unmerged and task closed
    done --> queued: reopened
    dropped --> queued: reopened
    done --> [*]: cleanup removes the worktree
```

Some states are **not phases**: `blocked`, `paused` and `waiting-until` describe the ball, not the
position, since a task can be blocked while queued or while active. Equally, "waiting on CI" and
"waiting on a reviewer" are both `in-review` with a different ball.

### Ball: who acts next

| ball | means | typical source |
|---|---|---|
| `agent` | an agent session is working on it now | session status `working` (hooks) |
| `me` | the task's driver must act: answer a question, grant a permission, look at the agent's output, merge, decide about a closed PR | an open decision, a session waiting on input, an idle session, an approved and green PR awaiting a manual merge |
| `reviewer` | named people must review (`who` lists them) | PR review requests with no approval yet |
| `author` | the author of someone else's PR must act (review tasks only) | our review requested changes |
| `ci` | checks are running | pending checks |
| `dependency` | another task must finish first (`who` names it) | an open blocker edge in the tracker |
| `external` | something outside the system (`who` says what) | declared `blocked --on …` |
| `date` | nothing until a date (`until`) | declared `waiting-until` |
| `nobody` | deliberately parked, or nothing left to do | declared `paused`; phases `done` and `dropped` |
| `unknown` | the facts available can't decide | missing or contradictory inputs |

**The ball values fall into four groups**, so a reader can show a heading such as "Blocked"
without the model needing a blocked phase:

| group | balls | reads as |
|---|---|---|
| moving | `agent`, `ci` | nothing to do, it's progressing |
| needs a person | `me`, `reviewer`, `author` | someone named has to act |
| blocked | `dependency`, `external` | can't move until something else happens |
| parked | `date`, `nobody` | deliberately not moving |

`unknown` stands outside the groups and is always shown.

**Why blocked is a ball, not a phase.** There are two kinds of blocked, and both can happen at any
point in the lifecycle:
- **`dependency`** (another task first) is a *fact*. It comes from a blocker edge in the tracker,
  `who` names the task, and it clears itself when that task closes.
- **`external`** (outside circumstances) is a *claim*. It is declared with `blocked --on <what>`,
  with an optional `until` to look again, after which the `overdue` flag fires.

A task can be blocked while `queued` (can't start), `active` (waiting for credentials midway),
`in-review` (a release freeze) or `landed` (waiting on a deploy before closing). A blocked phase
would erase that position, so nothing would say where the task resumes. As a ball, the task reads
`active · blocked on ctx-17`, and when ctx-17 closes the ball moves while the phase stays right.
The same reasoning keeps `waiting on CI` and `waiting on a reviewer` as balls rather than phases.

"me" is the **driver**: the tracker assignee, else whoever claimed the task. In a team context it
can be someone else, and a reader shows `ball: me (who: pat)` as `waiting on pat`. The person
running the reader sees their own tasks as "waiting on you".

### Flags

`stalled` (the ball is `agent` but no session is alive, or nothing changed for hours),
`session-dead`, `ci-failing`, `conflicts` (the PR can't merge cleanly), `overdue` (an `until` has
passed), `declared-stale` (the declared state contradicts the facts; see "Declared state" below),
`unpushed` (local commits on no remote), `needs-finish` (`landed` for longer than a short grace
period). The flags take over `declared-state.md`'s reader-side cross-checks, which become part of
the model instead of each reader's own logic.

## Where each fact comes from

The derivation is a **pure function**, like `task-state.sh` and `cleanup-verdict.sh` today:
every input is gathered by the caller, nothing is looked up inside, and `unknown` is never
resolved into a confident answer. That keeps it testable without a repo, tracker or network, and
lets any reader compute it for any task, including other people's tasks that have no local state.

| input | seam | fields used |
|---|---|---|
| tracker task | `tracker.sh get/list` | `status`, assignee, blocker edges, open decisions, declared `state` |
| change request | **new `forge.sh`** (below) | mode, `state` (`draft`/`open`/`merged`/`closed`), review decision, requested reviewers, checks (`pending`/`passing`/`failing`), mergeable |
| git | local | branch exists, commits ahead, dirty, unpushed, merged into the default branch (`merge-state.sh`) |
| sessions | the state directory (kiro plan §4.1) | live sessions on the task, their status, open question or permission |
| cleanup verdict | `cleanup-verdict.sh` | done-family answer, as `task-state.sh` uses it today |

Ladder order (first match wins; the precedence is the design, as in `task-state.sh`):

1. Tracker closed → `done` if anything landed or the task carries `no-pr-needed`, else `dropped`.
2. Merged into the default branch → `landed` (ball `me`, flag `needs-finish` after the grace period).
3. A non-draft PR is open → `in-review`. The ball is `ci` if checks are pending, `reviewer` if
   reviews are outstanding, `me` if approved and green (merge) or if changes were requested and
   no session is on it. With changes requested and a session working, the phase is `active`
   instead.
4. A branch, worktree or draft PR exists → `active`. The ball is `agent` if a session is working,
   `me` if a session waits on input or a decision is open, `dependency` if a blocker is open, and
   otherwise from the declared state.
5. Otherwise → `queued` (ball `dependency` if blocked, else `me`).

### Declared state becomes input, not a rival

The declared state stays, since it is the only way to say `paused`, `blocked on X` or
`waiting until`. In this model it **only ever sets the ball, never the phase**: `waiting-on-me`
and `waiting-on-action` → `me`, `working` → `agent` or a named person, `waiting-on-review` → `reviewer`,
`blocked` → `external`, `paused` → `nobody`, `waiting-until` → `date`. `done-pending-cleanup` is
redundant with phase `landed`/`done`, and is kept only as an alias. When facts contradict the
declared value (declared `waiting-on-review` but the PR merged), the facts win the ball, and the
flag `declared-stale` is raised. That is today's "state stale" rule, made part of the model.

### Mapping today's derived states

| `task-state.sh` today | phase · ball |
|---|---|
| `unstarted` | `active` · `agent`/`me` (with a worktree) or `queued` |
| `blocked` | `queued`/`active` · `dependency` |
| `in-progress` | `active` · `agent`/`me` |
| `waiting-on-ci` | `in-review` · `ci` |
| `waiting-on-human` | `in-review` · `reviewer` or `me` |
| `merged-needs-finish` | `landed` · `me` (+ `needs-finish`) |
| `done-awaiting-delete` | `done` · `nobody` |
| `done-followups-elsewhere` | `done` · `nobody` (with a follow-up note) |
| `reviewing` | review task: `reviewing` (below) |

So `baton:status` keeps its readable output and gains the ball and flags. `task-state.sh`
becomes `workflow-state.sh`, with the old names as a compatibility rendering until callers move.

## Review tasks: a small machine of their own

A review task (reviewing someone else's PR, `pr-review`) has its own three phases, since none of
the author's phases fit it:

| phase | ball |
|---|---|
| `reviewing`: our review is not submitted, or the author pushed since our last one | `me` |
| `reviewed`: our latest review stands | `author` (we requested changes), `nobody` (we approved or commented) |
| `done`: the review task is closed | `nobody` |

The inputs are `review-state.sh` and `pr-review.sh sync` as they are today, through the forge seam.

## PRs are optional: integration modes

How a finished change reaches the default branch is a per-context setting, overridable per repo
(and later per task):

```yaml
integration:
  mode: pull-request        # pull-request | direct | none
  forge: github             # github | gitlab   (pull-request mode only)
  review: required          # required | self | none   (who must look before it lands)
  merge: manual             # manual | auto-when-green  (generalises autonomous-safe)
```

| mode | the integrate step | phases used | gates |
|---|---|---|---|
| `pull-request` | `baton:pr` opens a PR/MR through the forge; landing is a merge by anyone, or by `baton:finish` when `merge: auto-when-green` | all | `pre_pr` before opening; CI and reviews on the forge |
| `direct` | `baton:finish` merges the branch into the default branch locally and pushes. No forge is needed | `in-review` only with `review: self` (a local gate where the ball is `me` until the driver says "land it") | `pre_pr` (as `pre_integrate`) runs before the merge; there is no CI gate unless a hook runs it |
| `none` | nothing to integrate: the work happened in a live system or a document. This generalises today's `no-pr-needed` label | `active → landed` by declaration | `pre_finish` |

The task's mode is recorded with the task (the branch registry already records branches; it gains
the mode), so a later reader doesn't guess from the absence of a PR. `no-pr-needed` remains as the
`none`-mode marker for existing tasks.

**Hook names stay.** `pre_pr` keeps its name and gains the alias `pre_integrate`. In `direct` mode
it runs before the local merge, so a context's gates still apply.

## The forge seam

`gh` is called directly from about ten skills and scripts (`pr`, `finish`, `resume`, `status`,
`merge-state.sh`, `review-state.sh`, `pr-review.sh`, `branch-prune.sh`, `home-requests.sh`, …).
That is the `bd` situation from before `tracker.sh`, and GitLab merge requests can't be added
without first fixing it. So, the same pattern:

- `scripts/forge.sh <verb>` → `scripts/forge/github.sh` (moved from today's code),
  `forge/gitlab.sh` (`glab`) later.
- Verbs (sketch): `change-create`, `change-get <branch|number>` (normalised state, draft, review
  decision, reviewers, checks, mergeable, url), `change-merge`, `change-reviews`, `review-post`,
  `repo-default-branch`.
- The **change object** is defined once in `references/forge.md`, with GitHub's PR and GitLab's
  MR vocabularies mapped into it: GitLab `opened`/`merged`/`closed`, approvals and pipelines map
  to `open`/`merged`/`closed`, `review_decision` and `checks`.
- The rule, as for `bd`: **no skill calls `gh` or `glab`**. A test enforces it.
- `integration.mode: direct` and `none` need no forge at all.

## Where the state lives

The derived workflow state is written into the state directory's `tasks/<leaf>.json` (kiro plan
§4.1), so that a reader that watches the directory gets it without recomputing:

```json
{
  "schema": 2, "leaf": "ctx-42", "tracker": {"title": "…", "assignee": "pat", …},
  "last_activity": {"at": "…", "what": "session: tool call", "source": "hook"},
  "workflow": {
    "phase": "in-review", "ball": "reviewer", "who": ["sam"], "until": null,
    "flags": ["ci-failing"],
    "inputs": {
      "tracker": {"status": "in_progress", "declared": "waiting-on-review"},
      "change":  {"mode": "pull-request", "state": "open", "draft": false,
                  "review_decision": "review_required",
                  "checks": {"state": "failing", "failing": ["test"], "pending": []}},
      "git":     {"commits_ahead": 3, "dirty": false, "unpushed": 0},
      "sessions": [{"id": "…", "agent": "kiro", "status": "idle"}]
    },
    "observed_at": {"tracker": "…", "change": "…", "git": "…", "sessions": "…"}
  }
}
```

- **The envelope is fixed by [`references/state.md`](../baton/references/state.md).** The change
  request's identity (forge, number, url) is the task file's top-level `change`, written by
  `baton:pr`; `inputs.change` holds only its observed state, so the number has one home.
- **Inputs are snapshots, and dated per source.** Session facts are pushed by hooks within
  seconds. Tracker and forge facts change without baton seeing it (a teammate reviews, CI
  finishes), so they are **refreshed** (`state.sh refresh`): by baton's own skills when they act,
  by every `tracker.sh` write, by the home session's sweep, by a session hook that finds them over
  15 minutes old, when a frontend asks (`frontend.sh refresh`), and optionally by a small poller
  (from launchd or cron, every few minutes for tasks in `in-review`). A reader shows the age of what it shows.
- **`last_activity`** is the newest activity of any kind on the task (a session event, a
  lifecycle step, a tracker or PR change seen on refresh), with what it was. Readers show it as a
  column, and the `stalled` flag is computed from it (`jbh-2t9p`).
- **The tracker's view of each task is copied in** (schema 2): its record, decisions and
  branches, each dated with `observed_at`, so a reader needs no tracker of its own. This
  supersedes both the earlier "no tracker facts in the directory" recommendation and schema 1's
  "only the title" rule: the facts the phase is derived from have to sit next to it, or the state
  can't be audited.
- **Every active task of the context**, not only those with a worktree or session on this
  machine, has a task file (state.md, `context.json`); sessions stay machine-local.

## Transitions are tracked

Every change of a task's workflow state is recorded, which gives an audit trail, durations (time
in review, time blocked, time waiting on the driver), and the basis for `last_activity` and
`stalled`.

**What counts as a transition:** a change in the derived `phase`, `ball` (including `who`) or
`flags`. Raw hook events are not transitions: "a tool was called" changes nothing a reader shows,
and logging it would rebuild the noisy log this avoids.

**Where it goes: an append-only log plus a snapshot.**

- **Appended** as one line to `events/<leaf>.jsonl`, the event log the state directory already
  has:
  ```json
  {"kind": "transition", "at": "…", "occurred_at": "…", "from": {"phase": "active", "ball": "agent"},
   "to": {"phase": "in-review", "ball": "ci"}, "cause": "change opened #412", "source": "skill:pr"}
  ```
  An append is the cheapest write there is (nothing is rewritten). Small appends from several
  writers (hooks from different sessions, skills) don't interleave on a local filesystem. A
  watcher reads only the new lines.
- **The snapshot** `tasks/<leaf>.json` is rewritten, by writing a temporary file and renaming it,
  **only when a shown value changes**. `last_activity` is coalesced to at most one rewrite a
  minute.

**`occurred_at` beside `at`.** Facts from the forge and the tracker change while no baton session
is watching and are seen at the next refresh. `at` is when baton observed the change, and
`occurred_at` is when it happened, if the source says (review `submitted_at`, `merged_at`).
Durations use `occurred_at` when present, so "time in review" isn't off by the poller's sleep.

**Not in the tracker.** Each tracker write is a commit and a push, and the tracker already keeps
the big moves durably (claim, branch registry, declared state, close). Instead,
`baton:cleanup-worktrees` writes **one summary note** per task (its timeline and time per phase)
before it deletes the task's files: one tracker write per task in total.

**Volume.** A task changes phase about 5–8 times in its life, and its ball a few times per agent
turn. Across a busy day that is a few hundred lines of about 150 bytes each, under 100 KB. That is
small next to what fermata's own session hooks used to write (a session's JSON on every tool
call); the state directory's writer avoids that by writing only on change.

**Retention.** The log goes with the task's files at cleanup, after the summary note. Keeping an
`archive/` of finished logs for cross-task metrics is a later, opt-in decision.

## Phased tasks

- **W1: the contract.** `references/workflow-state.md`: phases, balls, flags, the transition
  diagram, the ladder and the mapping table above. `scripts/workflow-state.sh`, a pure function,
  with tests built from today's `test-task-state.sh` cases plus the new ones (review balls, modes,
  back-edges). `baton:status` renders it, and `task-state.sh` becomes a compatibility shim.
  *Landed in baton 0.39.0 (`jbh-ljp4.4`): the derivation is `baton-state`'s `workflow` module,
  run as `baton-hook state derive` behind `scripts/workflow-state.sh`, with its tests in Rust.*
- **W2: the forge seam.** `references/forge.md`, `forge.sh` + `forge/github.sh`. Move every `gh`
  call behind it, and add a test that no skill calls `gh`. No GitLab yet. *Landed in baton
  0.36.0 (`jbh-ljp4.5`). fermata read PRs through it from baton 0.37.2 / fermata 0.3.0
  (`jbh-ljp4.7`); since state format 2 it reads none: baton writes each branch's change request
  into the task file and fermata reads it there.*
- **W3: integration modes.** The `integration:` config block and schema; `direct` mode in
  `baton:finish`; `none` mode replacing the `no-pr-needed` special cases (the label kept as an
  alias); `merge: auto-when-green` subsuming `autonomous-safe` (the label kept as an alias).
- **W4: state directory writes.** `tasks/<leaf>.json` gets `workflow`, rewritten only on change;
  every transition is appended to `events/<leaf>.jsonl`; cleanup writes the one summary note; `state.sh refresh` and the optional poller.
- **W5: GitLab.** `forge/gitlab.sh` with `glab`, when a context needs it.

W1 is independent of everything else. W2 is independent of the kiro work. W4 depends on the
state directory (kiro plan Phase 4a).

## Open decisions

Answered 2026-12-02: **GitLab** is not expected soon. W2 builds the forge seam with GitHub only,
and W5 (GitLab) stays last. The change object is still defined for both.

Answered 2026-12-02: **the phase set** is confirmed as written: `queued, active, in-review,
landed, done, dropped`, with `landed` kept as its own phase and who-acts-next as the separate
ball axis.

1. **Integration-mode granularity.** Per context with a per-repo override (recommended), or also
   per task from the start?
2. **Refreshing external facts.** Skills and the sweep only, or also a background poller
   (launchd/cron) for `in-review` tasks? Recommended: the poller, opt-in, because in a team
   context reviews and CI change while no baton session is running.

