# baton lifecycle hooks

Every place a baton context can inject its own behaviour into the workflow, what fires each one,
and what it gets.

A **lifecycle hook** is a list of actions in your `context.yaml`. baton runs them at fixed points
in the task lifecycle — dispatching a worktree, opening a PR, finishing a task, cleaning up. They
are how a context adds its own gates and side effects **without editing the plugin**: your
typecheck before a PR, your test suite before a bead closes, your tmux teardown after a worktree
goes away.

There are exactly **seven**, grouped by which session they run in:

```yaml
hooks:
  home:                 # the orchestrator session you start tasks from
    on_dispatch: []
    on_cleanup: []
  worker:               # the session running inside a task's worktree
    on_resume: []
    pre_pr: []
    pre_finish: []
    post_finish: []
    on_review_notes: []  # review tasks only
```

`baton:configure` scaffolds this block, `baton:remember` and the retrospective can append to it,
and [`context.schema.json`](./context.schema.json) rejects any key that isn't one of the seven — a
typo'd hook name is an error, not a silent no-op.

> [!NOTE]
> **These are not the same thing as the hooks in [`baton/hooks/`](../hooks/).** That directory
> holds *Claude Code harness* hooks (`SessionStart`, `PreToolUse`) that ship with the plugin and
> apply to every context: session detection, the guard that blocks branch creation in a member
> repo's primary clone, and the guard that blocks a task's session from committing in another
> task's worktree. You don't configure those; they aren't the subject of this
> document. "Hook" below always means a lifecycle hook in your `context.yaml`.

---

## The seven at a glance

| Hook | Session | Fires in | Fires when | Failure |
|---|---|---|---|---|
| `home.on_dispatch` | home | `baton:start` (Step 7) | after the worktree + branch exist, before the worker session is launched | not a gate |
| `home.on_cleanup` | home (or its background scan agent) | `baton:cleanup-worktrees` (Step 4) | once **per worktree removed** — auto-removed or confirmed | not a gate |
| `worker.on_resume` | worker | `baton:resume` (Step 5) | after the bead loads and the branch is confirmed unmerged, before work begins | not a gate |
| `worker.pre_pr` | worker | `baton:pr` (Step 3) | before the doc pass and the PR is opened (`forge.sh change-create`) — **skipped if a PR is already open** | **gate** — stops the PR |
| `worker.pre_finish` | worker | `baton:finish` (Step 2) | before acceptance criteria are even checked | **gate** — stops the finish |
| `worker.post_finish` | worker | `baton:finish` (Step 6) | after the bead is closed, before cleanup is signalled | not a gate |
| `worker.on_review_notes` | worker (a review task's) | `baton:resume` (Step 3b) | after a review is posted, when it carried non-blocking notes the user confirmed | not a gate |

A **gate** means: if an action fails, the skill stops and reports instead of continuing. It won't
open a PR or close a bead over a red gate. `autonomous-safe` does **not** relax this — that label
skips waiting for a human's *confirmation*, never a failing check.

Those skills are the only ones with hook points. `baton:task-add`, `baton:split`,
`baton:doctor` and the rest have none. `baton:status` is the deliberate case: it reports where a
worktree's task stands and fires **nothing**, including `worker.on_resume`, because a read-only
report that could trigger a hook is not one you'd run just to look around. `baton:session-start` has none of its own either, but its
default `cleanup` startup task invokes `baton:cleanup-worktrees` — so `on_cleanup` does fire from
an ordinary `<name>-start`, one lane over.

---

## Where they sit in the flow

The [baton README](../README.md#-the-workflow-end-to-end) has the full end-to-end diagram — three
sessions, six skills — with the six hook points of an ordinary task marked on it. Read that first if you want the
shape; the table above is the same information keyed by hook.

The one part worth pulling out here is the pair of **gates**, since they're the only hooks that
can change what the workflow does:

```mermaid
flowchart LR
    A["baton:pr"] --> B(["pre_pr"])
    B -->|all actions pass| C["doc pass → open PR"]
    B -->|any action fails| D["stop + report<br/><i>no PR opened</i>"]
    E["baton:finish"] --> F(["pre_finish"])
    F -->|all actions pass| G["verify criteria → close bead"]
    F -->|any action fails| H["stop + report<br/><i>bead stays open</i>"]

    classDef hook stroke-width:3px,stroke-dasharray:4 3;
    class B,F hook;
```

---

## How an action is executed

Each entry in a hook list is a string, and it may be either:

- **a shell command** — `npm run typecheck`, `npm run lint -- --max-warnings=0`
- **a natural-language instruction** — *"Copy `.envrc` from the repo root into the new worktree if
  the repo has one and the worktree doesn't yet…"*

baton doesn't parse the difference; the skill's agent reads the entry and does the sensible thing.
Actions run **in order**, and for a gate, the first failure stops the rest.

Two consequences worth internalizing:

1. **Every action must stand alone.** Each one is executed as its own step, so shell state does
   not carry between entries. `cd` in one action, an exported variable in another — none of it
   survives. Chain with `&&` inside a single entry if you need sequencing, or wrap in a subshell:
   `(cd "$WT" && direnv allow)`.
2. **The variables below are values the agent has in hand at that point**, substituted into your
   action. Write them as `"$LEAF"`, `"$SESSION_NAME"` and so on — quoted, since a `SESSION_TITLE`
   contains spaces.

---

## What a hook gets

The task **identity group** is the set of names one unit of work has, all derived in one place
([`scripts/task-identity.sh`](../scripts/task-identity.sh)) so nothing can drift:

| Variable | What it is | Example |
|---|---|---|
| `LEAF` | the bead id | `jbh-zvs` |
| `SLUG` | the written, human-readable half | `kids-overnight-hvac` |
| `BR` | the branch, from `naming.branch` | `jbh-zvs-kids-overnight-hvac` |
| `DIR` | the worktree directory name, from `naming.dir` | `jbh-zvs-kids-overnight-hvac` |
| `SESSION_NAME` | tmux session name | `kids-overnight-hvac-jbh-zvs` |
| `SESSION_TITLE` | Claude Code session title | `kids overnight hvac (jbh-zvs)` |
| `SESSION_NAME_LEGACY` | transitional: the pre-identity-group name | `baton-jbh-zvs-kids-overnight-hvac` |
| `TASK_KIND` | `task`, or `review` for a review of somebody else's PR | `task` |
| `REVIEW_PR` | the PR a review task reviews; empty for a task | `482` |

`BR` and `DIR` default to the same `{leaf}-{slug}` string but are **independently configurable**
and may differ — a context with `naming.branch: "{jira}/{slug}"` gets branch `DOT-1234/x` in
directory `jbh-zvs-x`. Build paths from `$DIR` and git refs from `$BR`; never substitute one for
the other, and never parse either to recover `$LEAF` (see below).

Plus the path variables, which only some hooks get:

| Variable | What it is | Example |
|---|---|---|
| `REPO` | the member repo's primary clone | `~/code/homebernetes` |
| `WT_BASE` | the worktree base for that repo | `~/code/homebernetes-worktrees` |
| `WT` | this task's worktree | `~/code/homebernetes-worktrees/jbh-zvs-kids-overnight-hvac` |

### Availability per hook

| | `on_dispatch` | `on_cleanup` | `on_resume` | `pre_pr` | `pre_finish` | `post_finish` | `on_review_notes` |
|---|---|---|---|---|---|---|---|
| `LEAF` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `SLUG` | ✅ | ✅ | ✅ | ➖ | ➖ | ➖ | ✅ |
| `BR` | ✅ | ✅ | ✅ | ✅ | ➖ | ➖ | ✅ |
| `DIR` | ✅ | ✅ | ✅ | ➖ | ➖ | ➖ | ✅ |
| `SESSION_NAME` | ✅ | ✅ | ✅ | ➖ | ➖ | ➖ | ✅ |
| `SESSION_TITLE` | ✅ | ✅ | ✅ | ➖ | ➖ | ➖ | ✅ |
| `SESSION_NAME_LEGACY` | ✅ | ✅ | ✅ | ➖ | ➖ | ➖ | ✅ |
| `TASK_KIND` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ (always `review`) |
| `REVIEW_PR` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `REPO` | ✅ | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ |
| `WT_BASE` | ✅ | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ |
| `WT` | ✅ | ✅ | ➖ (it's the cwd) | ➖ (cwd) | ➖ (cwd) | ➖ (cwd) | ➖ (cwd) |
| `PR_URL` | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ | ✅ |
| `REVIEW_EVENT` | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ | ✅ |
| `REVIEW_URL` | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ | ✅ |
| `REVIEW_NOTES_FILE` | ➖ | ➖ | ➖ | ➖ | ➖ | ➖ | ✅ |

✅ = the skill computes and exports it before running your actions. ➖ = not guaranteed; don't
rely on it.

**`TASK_KIND` is how a hook tells a review from a task.** A review task
(`baton:start --review`, the `pr-review` label) works on somebody else's PR, so any ticket behind
it belongs to the author. Ticket glue keyed on a label, such as an `on_resume` that starts a JIRA
issue or a `post_finish` that closes one, must not touch it. Guard on the variable rather than
grepping labels:

```bash
[ "$TASK_KIND" = review ] || <start the ticket>
```

It comes from the identity carrier, so it is set for every hook, and it is `task` for every
worktree created before review tasks existed. `baton:pr` never runs on a review leaf, so a
`pre_pr` hook never sees `review`.

**The ➖ cells are recoverable.** Every worker hook runs with the worktree as its cwd, and the
worktree carries its whole identity in the carrier `baton:start` wrote there. Recover it *inside
the same action* that needs it (remember: nothing carries to the next entry):

```bash
eval "$("$BATON/scripts/task-identity.sh" --worktree "$PWD" --format env)" && <your command>
```

Use `--worktree`, not `--branch`. The branch is configurable and may be free-form, so parsing it
is a back-compat fallback the helper applies for you — not something a hook should do itself.

…where `$BATON` is the plugin root. `CLAUDE_PLUGIN_ROOT` is set when the skill runs, but don't
count on it reaching your action's shell — locate the root inside the action with the same
cascade the skills use, documented in [`locating-baton.md`](./locating-baton.md) (harness env, then
dev clone, then the installed plugin).

Never re-derive a session name or title by hand — `task-identity.sh` is the only place that
transform lives, and reimplementing it is exactly the drift the identity group exists to prevent.

---

## Hook reference

### `home.on_dispatch`

**Fires:** in `baton:start`, immediately after the worktree and branch are created (and deps
installed), immediately before the handoff launches the worker session.
**cwd:** the home session's — the workspace repo, *not* the new worktree.
**Gets:** the full identity group, plus `REPO` and `WT_BASE`.

This is the "prepare the worktree before anyone works in it" point. Anything that has to exist
before the worker's first prompt belongs here, because after this the worker is on its own.

The canonical use is seeding files `git worktree add` won't check out. Gitignored files are never
carried into a new worktree, and `post-checkout` does not reliably fire for one, so a `.envrc`
has to be copied explicitly — and then approved, because direnv treats the copy as unapproved
content at its new path even when byte-identical to an already-allowed file elsewhere:

```yaml
on_dispatch:
  - 'if [ -f "$REPO/.envrc" ] && [ ! -f "$WT_BASE/$BR/.envrc" ]; then cp "$REPO/.envrc" "$WT_BASE/$BR/.envrc"; fi'
  - 'if [ -f "$WT_BASE/$BR/.envrc" ] && command -v direnv >/dev/null 2>&1; then (cd "$WT_BASE/$BR" && direnv allow); fi'
```

**Caveats:**
- `WT` is `$WT_BASE/$DIR` — **not** `$WT_BASE/$BR`, which is only the same string when the
  context leaves `naming.branch` and `naming.dir` at their shared default.
- It fires for **every** work mode, including `in-place`, where no worktree was created and `$WT`
  therefore does not exist. Guard with `[ -d ... ]` if that matters.
- It cannot change the branch, the leaf, or the identity group; those are already minted and
  recorded in the worktree's identity carrier, which the worker reads regardless.

### `home.on_cleanup`

**Fires:** in `baton:cleanup-worktrees`, once per worktree actually removed — both the
auto-removed *confirmed-ready* ones and the ones you confirmed by hand. It does **not** fire for
worktrees that were merely inspected and kept. `baton:finish` applies the same logic in the one
case where it removes a worktree directly (running from outside a finished worktree).
Since 0.10.0 the scan runs in a background agent by default, so for auto-removed worktrees the
hook fires from that agent (same cwd, same `context.yaml`, same identity group); for the ones
you confirm, it fires from the home session itself once you've said yes.
**cwd:** the home session's.
**Gets:** the full identity group, plus `WT` (the worktree path being removed).

This is where the worker's tmux session dies. `baton:configure` seeds it by default, because the
new-session handoff otherwise leaks a session every time:

```yaml
on_cleanup:
  - '[ -n "$SESSION_NAME" ] && [ "$SESSION_NAME" != "$([ -n "$TMUX_PANE" ] && tmux display-message -p -t "$TMUX_PANE" "#S" 2>/dev/null)" ] && tmux kill-session -t "=$SESSION_NAME" 2>/dev/null || true'
```

That target is *the same string* `baton:start` used to create the session — both come from
`task-identity.sh` reading the same identity carrier — so the teardown agrees with the launch by
construction. It holds for a custom
`handoff.launcher` too: a launcher is *handed* `$SESSION_NAME`, it does not derive one.

Agreeing on the name only helps when there *is* a name, though, and the hook runs in the home
session — usually inside tmux itself. Three guards keep the teardown off the session it runs in:

- **`[ -n "$SESSION_NAME" ]`** — tmux resolves an empty `-t` to the *current* session, so a bare
  `tmux kill-session -t "$SESSION_NAME"` with an empty name kills the home session running the
  cleanup — which is how this guard came to exist: a reap that yielded an empty `SESSION_NAME`
  took the home session down with it.
- **`!= <the session this hook runs in>`** — a `SESSION_NAME` leaking into the home session's
  own environment (a home session started from inside a worker, an export left behind) would
  otherwise name the home session outright. The current session is read with
  `tmux display-message -p -t "$TMUX_PANE" "#S"`, targeted at this process's own pane: an
  untargeted `display-message` reports the client's *most recent* session when `$TMUX` is unset
  (as in an agent's subshell), which can be some other session entirely. Outside tmux
  `$TMUX_PANE` is empty, the comparison is against `""`, and there is nothing to self-kill.
- **`-t "=$SESSION_NAME"`** — the `=` makes tmux match the name exactly. Without it a target
  that matches no session falls through to prefix and pattern matching, so tearing down
  `jbh-abc-fix` after its session already exited could kill a live `jbh-abc-fix-tests`.

`baton:doctor` flags an `on_cleanup` entry that still has the older, unguarded form and offers
this line as the rewrite.

**Caveats:**
- **Don't assume `$WT` still exists.** The skill removes the worktree and runs the hook as parts
  of the same removal without pinning an order between them. Treat `$WT` as an identifier for
  *which* worktree this is, not as a directory you can read.
- If `on_cleanup` is empty, `baton:cleanup-worktrees` says so — because the tmux session will
  leak.
- Worktrees created before the identity group existed still carry the old
  `baton-<branch>` session name. `$SESSION_NAME_LEGACY` is exported for exactly that window; add
  a second teardown line if `tmux ls` still shows one.

### `worker.on_resume`

**Fires:** in `baton:resume`, after the leaf bead has loaded, before the agent starts working the
acceptance criteria.
**cwd:** the worktree.
**Gets:** the full identity group.
**Skipped when** `baton:resume` finds the branch already merged — it routes to `baton:finish` (or
stops, if the bead is closed too) rather than implementing anything, so setup for implementing has
nothing to set up for.

Empty by default, and usually stays that way — most per-worktree setup is better done in
`on_dispatch`, which runs before the session even opens. Reach for `on_resume` when something must
happen **inside** the worker session, or on **every** resume rather than once at dispatch: warming
a dev server, re-installing deps that drift, printing a context-specific reminder.

**Caveats:**
- It runs on every resume of that worktree, not once per task. Make actions idempotent.
- It is not a gate — a failure here won't stop the session from proceeding.
- It cannot change which bead the session picked up. That comes from the worktree's identity
  carrier, read upstream of this point.

### `worker.pre_pr`

**Fires:** in `baton:pr` Step 3 — after the "is there already an open PR?" check, before the
documentation pass and before the PR is opened (`forge.sh change-create`).
**cwd:** the worktree.
**Gets:** `LEAF` and `BR` reliably; recompute the rest if you need it.

**This is the PR gate for the context** — the main reason most people write a hook at all:

```yaml
pre_pr:
  - npm run typecheck
  - npm run lint
```

If any action fails, no PR is opened; the skill reports the failure instead. It also holds for
`autonomous-safe` leaves: they skip the human confirmation at PR/merge, never the gate.

**Caveats:**
- **It doesn't fire when a PR is already open.** `baton:pr` short-circuits at Step 2 and reports
  the existing URL, so `pre_pr` is a *PR-creation* gate, not a per-push one. It runs on one
  machine, at PR-open time, once — anything that must hold for every push belongs in CI.
- It cannot modify the PR title or body — that's composed after it, from the commits and the bead.

### `worker.pre_finish`

**Fires:** in `baton:finish` Step 2 — the very first thing after the context and bead resolve, and
notably **before** acceptance criteria are verified, before the documentation pass, and before the
bead closes.
**cwd:** the worktree.
**Gets:** `LEAF` reliably; recompute the rest if you need it.

The "don't let this be called done unless it passes" gate:

```yaml
pre_finish:
  - npm test
```

Fail here and the bead stays open. Again, `autonomous-safe` does not relax it.

**Caveats:**
- Because it runs before criteria verification, it can't see that verdict. It's a mechanical gate
  (tests, build, lint), not a judgement about whether the work is right.
- It's usually a superset of `pre_pr`, not a replacement — `pre_pr` catches problems while the PR
  is still cheap to amend; `pre_finish` catches whatever changed after it opened.

### `worker.post_finish`

**Fires:** in `baton:finish` Step 6 — after the bead is closed (or deliberately left open), before
the merge/cleanup signalling of Step 7 and before the retrospective.
**cwd:** the worktree.
**Gets:** `LEAF` reliably; recompute the rest if you need it.

The "task is done, tell someone" point: post a notification, append to a work log, kick a
downstream sync. Empty by default.

**Caveats:**
- Not a gate — a failure won't un-close the bead.
- The PR may or may not be merged yet at this point; merge handling is Step 7, *after* this hook.
  If your action depends on the merge, check for it with baton's own helper rather than assuming,
  or hand-rolling a check that misses squash merges:
  ```bash
  eval "$("${CLAUDE_PLUGIN_ROOT:?}/scripts/merge-state.sh" --branch "$BR" --format env)"
  [ "$MERGED" = yes ] || exit 0
  ```
- It must not remove the worktree. A session cannot delete its own cwd; that's what the
  `ready-for-worktree-delete` label and a later `baton:cleanup-worktrees` pass are for.
- A task whose work happened outside the repo has no merge to wait for, so the snippet above
  correctly exits 0 for it and your action never fires. If it should fire for those too, key on
  the task being finished rather than on the merge — `$MERGED = yes` or the leaf carrying
  `no-pr-needed`.

### `worker.on_review_notes`

**Fires:** in a **review task's** worker session (`baton:start --review`), from `baton:resume`
Step 3b, right after `pr-review.sh post` reports `posted` for a review that carried non-blocking
notes, and only when the user said yes to those notes along with the review. Never for an
ordinary task, and never when the post was refused or failed.
**cwd:** the review worktree.
**Gets:** the identity group (`TASK_KIND` is always `review`), plus:

| Variable | What it is | Example |
|---|---|---|
| `PR_URL` | the PR just reviewed (the post result's `pr`) | `https://github.com/acme/api/pull/482` |
| `REVIEW_EVENT` | the verdict posted: `APPROVE`, `COMMENT` or `REQUEST_CHANGES` | `APPROVE` |
| `REVIEW_URL` | the posted review (the post result's `review_url`; may be empty) | `https://github.com/acme/api/pull/482#pullrequestreview-1` |
| `REVIEW_NOTES_FILE` | a Markdown file holding the notes, exactly as the user confirmed them | `/tmp/…/review-notes.md` |

This is the **"linked ticket"** extension point. baton's review verdict rule (`baton:resume`,
Step 3b) is: if something must change, `REQUEST_CHANGES`; if all that's left is non-blocking,
`APPROVE` (or `COMMENT`), and the non-blocking notes go **on the ticket linked to the PR** rather
than in the review, where they would read as conditions on the approval. Which ticket that is,
and how to write to it, is the context's business — baton only knows the PR. A context whose PR
titles carry a JIRA key might say:

```yaml
on_review_notes:
  - "Find the JIRA key in the title of $PR_URL and add the contents of $REVIEW_NOTES_FILE to
     that issue as a comment, ending with a link to $REVIEW_URL."
```

**When it's empty** there is nowhere to send the notes, so `baton:resume` folds them into the
review body under a "Non-blocking" heading instead — the verdict rule still holds, the notes are
just delivered on the PR.

**Caveats:**
- Not a gate — the review is already posted when it fires. A failed action is reported along with
  `$REVIEW_NOTES_FILE`'s path, so the notes can be posted by hand; they are never lost.
- Posting to a ticket is as outward-facing as posting the review. The user's yes to the draft
  covers both, because both were shown; the hook must post the file as written, not redraft it.
- The ticket belongs to the PR's author, so this is the one place a review task's hook *should*
  touch ticket glue. A context's other ticket hooks still guard on `TASK_KIND` (above).

---

## Choosing a hook

```mermaid
flowchart TD
    Q0{"When does it<br/>need to happen?"}
    Q0 -->|before anyone works in the worktree| A1["home.on_dispatch"]
    Q0 -->|every time the worker session opens| A2["worker.on_resume"]
    Q0 -->|it should block a bad PR| A3["worker.pre_pr"]
    Q0 -->|it should block calling the task done| A4["worker.pre_finish"]
    Q0 -->|after the task is done| A5["worker.post_finish"]
    Q0 -->|when the worktree goes away| A6["home.on_cleanup"]
    Q0 -->|after a review is posted| A7["worker.on_review_notes"]

    classDef hook stroke-width:3px,stroke-dasharray:4 3;
    class A1,A2,A3,A4,A5,A6,A7 hook;
```

By need:

| I want to… | Hook |
|---|---|
| copy or seed a file `git worktree add` won't check out | `home.on_dispatch` |
| approve direnv / prepare the environment for the new session | `home.on_dispatch` |
| install or warm something inside the worker session itself | `worker.on_resume` |
| run typecheck / lint before a PR can open | `worker.pre_pr` |
| require a changelog entry, or any project-specific PR precondition | `worker.pre_pr` |
| run the test suite before a bead can close | `worker.pre_finish` |
| notify a channel, log the completion, sync a downstream tracker | `worker.post_finish` |
| kill the tmux session (or any other per-worktree resource) | `home.on_cleanup` |
| put a review's non-blocking notes on the ticket linked to the PR | `worker.on_review_notes` |
| enforce something on every push | *not a hook — use CI* |
| record a durable preference or convention | *not a hook — use `guidance.md` via `baton:remember`* |

---

## What a hook can't do

Worth stating plainly, because the boundary isn't obvious:

- **It can't change the identity group.** `LEAF`, `SLUG`, `BR`, `DIR`, `SESSION_NAME`,
  `SESSION_TITLE` are minted once by `task-identity.sh`, recorded in the worktree's identity
  carrier, and read back from there everywhere downstream. Exporting a different value inside a
  hook changes nothing outside that action. To change the *formats* — including the branch and
  the worktree directory, both configurable since 0.5.0 — use the `naming:` block.
- **It can't change control flow beyond pass/fail.** A gate can stop the skill; nothing can make
  it skip a step, take a different branch, or run a different skill.
- **It can't pass state to the next hook.** No shared environment, no shared shell, no ordering
  guarantees between the hook and the skill's own steps beyond what's documented above. Write to a
  file if you genuinely need to hand something forward.
- **It can't edit the plugin, and shouldn't try.** Hooks are the extension point precisely so the
  plugin stays generic — everything context-specific lives in your workspace repo.
- **It isn't a substitute for CI.** Hooks run on one machine, at one moment, for whoever happens
  to be running the skill. Anything that must hold for every push, every contributor, or every
  merge belongs in CI.

## See also

- [`context.example.yaml`](./context.example.yaml) — the annotated `context.yaml`, hooks included.
- [`context.schema.json`](./context.schema.json) — the machine-readable contract; validate with
  `scripts/validate-context.sh` (or `baton:doctor`, which does it on every run).
- [`scripts/task-identity.sh`](../scripts/task-identity.sh) — the one place the identity group is
  derived, and the one seam for recovering it from a worktree (`--worktree <path>`).
- [`../README.md`](../README.md) — contexts, the task model, and the rest of the workflow.
