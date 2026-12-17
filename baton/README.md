# baton

**Context-aware, [beads](https://github.com/steveyegge/beads)-backed git-worktree workflow
orchestrator for Claude Code.** You conduct from a home session; each task is handed off —
*passed the baton* — to a fresh worker session running in its own git worktree, tracked by a
single bead, and brought home for review-and-confirm cleanup when it's done.

Part of the [maestro](../README.md) plugin collection. Prefix: `baton:`.

---

## 🧭 Many worlds, one tool — and they never mix

> [!IMPORTANT]
> **Your side projects, your day job, and the open-source org you help maintain are three
> different worlds. baton keeps them that way.**
>
> Each is a **context** — its own task tracker, GitHub owner, code root, startup routine, PR
> gates, and accumulated preferences. Add as many as you like. Nothing bleeds across.

```
~/.config/baton/registry.yaml          ← lists your workspaces; the only shared file
        │
        ├── ~/code/personal-workspace/     🏠 personal
        │      context.yaml                   tracker: ~/code/personal-tracking
        │      guidance.md                    owner:   your-user
        │                                     gate:    (none)
        │
        ├── ~/work/acme-workspace/         💼 work
        │      context.yaml                   tracker: ~/work/acme-tracking
        │      guidance.md                    owner:   acme-corp
        │                                     gate:    typecheck, test, changelog
        │
        └── ~/code/oss-workspace/          🌍 oss
               context.yaml                   tracker: ~/code/oss-tracking
               guidance.md                    owner:   some-org
                                              gate:    lint, test, DCO
```

**You never pick one manually.** `cd` into a repo and the right context activates — baton
matches your directory against each context's workspace repo and its `member_repos`. A task you start at work is
filed in the work tracker, opened under the work org, and gated by the work checks. Even
`baton:cleanup-worktrees` scopes to the active context by default, so a Friday tidy-up in your
personal session can't offer up your employer's worktrees.

Each context also *learns separately*: `baton:remember` and the retrospective fold preferences
into that context's own `guidance.md`. Your work conventions never leak into your OSS commits.

## 🔄 It updates itself — twice over

> [!TIP]
> **You never run an update command, and you never re-teach it the same lesson.**

**The plugin keeps itself current.** The `align` startup task — first in the default
`startup_tasks`, so it runs every time you open a home session — refreshes the marketplace and
runs `claude plugins update baton@maestro` unconditionally, then reports the result: up to
date, a restart needed to pick up an update that already landed, or a problem worth looking at
([why it doesn't gate the update on a version comparison](#is-the-plugin-actually-current)). It
also fast-forwards your member repos and syncs the context's tracker in the same pass, failing
soft so one bad pull never blocks the rest.

**And the workflow keeps improving itself — by asking.** Every task ends with a retrospective.
With `retro.enabled` (default: on, at `finish`), `baton:finish` puts one question to you:

> *Anything in this flow that could have gone better?*

Answer "nothing" and it stops there. Answer with something and baton classifies it — a durable
preference, a lifecycle hook, or a config change — then **proposes the specific edit** and
applies it only once you confirm. Say a project needs a changelog entry before every PR and it
becomes a `worker.pre_pr` hook; say you prefer terse commit subjects and it becomes a line in
`guidance.md`, which every skill loads on every run. `baton:remember` writes the same file on
demand, anytime.

Every iteration asks, so the workflow converges on how *you* work — one answer at a time. (The
prompt is skipped for `autonomous-safe` tasks, where no human is present to ask, and
`retro.when` controls which points trigger it.)

**Corrections become configuration** — and since `guidance.md` lives in each context's own
workspace repo, the learning is per-world and versioned in git. Your work conventions never
leak into your OSS commits, and you can see exactly when a preference was added, and why.

### Why this beats hand-rolling it

If you run several unrelated project sets and lean on git worktrees to parallelize, you end up
hand-managing a lot: which tracker to use, which repos belong where, spinning up sessions, and
cleaning up worktrees afterward. baton turns that into a small set of skills driven entirely by
**per-context config you own** — so the same plugin serves every context, and anyone can adopt
it by writing their own config (no plugin edits).

## 🎼 The workflow, end to end

One task travels through **three sessions**, and the only thing carried between them is a small
identity record inside the worktree's own git dir. Six skills, in order:

```mermaid
flowchart LR
    subgraph HOME["🏠 home session (orchestrator)"]
        direction TB
        SS["<b>baton:session-start</b><br/><i>align · doctor · cleanup · status</i>"]
        ST1["<b>baton:start</b><br/>resolve the leaf bead"]
        ST2["create worktree + branch<br/><code>git worktree add</code>"]
        HD(["hooks.home.on_dispatch"])
        ST3["hand off per work_mode<br/><i>launch worker session</i>"]
        SS --> ST1 --> ST2 --> HD --> ST3
    end

    subgraph WORKER["🌿 worker session (inside the worktree)"]
        direction TB
        RS["<b>baton:resume</b><br/>read leaf from the worktree carrier, load bead"]
        MC{"branch already<br/>merged?"}
        WR(["hooks.worker.on_resume"])
        IMPL["implement the acceptance criteria"]
        PR1["<b>baton:pr</b>"]
        WP(["hooks.worker.pre_pr"])
        PR2["doc pass → <code>forge.sh change-create</code>"]
        FI1["<b>baton:finish</b>"]
        WF(["hooks.worker.pre_finish"])
        FI2["verify criteria → doc pass → close bead"]
        WPF(["hooks.worker.post_finish"])
        FI3["label <code>ready-for-worktree-delete</code><br/>(+ <code>no-pr-needed</code> if nothing to merge)<br/>→ retrospective"]
        STA["<b>baton:status</b><br/><i>read-only: where does this stand?</i>"]
        RS --> MC
        MC -->|no| WR --> IMPL --> PR1 --> WP --> PR2 --> FI1 --> WF --> FI2 --> WPF --> FI3
        MC -->|"yes — nothing to implement"| FI1
        STA -.->|"reports, never acts"| MC
    end

    subgraph LATER["🏠 a later home session"]
        direction TB
        CW["<b>baton:cleanup-worktrees</b><br/><i>classify each worktree<br/>(background agent)</i>"]
        CW2["remove worktree + branch"]
        HC(["hooks.home.on_cleanup"])
        CW --> CW2 --> HC
    end

    ST3 -.->|new session| RS
    FI3 -.->|"label read later"| CW

    classDef hook stroke-width:3px,stroke-dasharray:5 4;
    class HD,HC,WR,WP,WF,WPF hook;
    classDef readonly stroke-dasharray:3 3;
    class STA readonly;
```

The dashed nodes are **lifecycle hook points** — the six places on this flow where your context
injects its own behaviour (a seventh, `hooks.worker.on_review_notes`, belongs to
[review tasks](#reviewing-prs)) (see [Config-driven customization](#config-driven-customization-no-plugin-edits) below,
and [`references/hooks.md`](./references/hooks.md) for the full reference).

**In the home session:**

1. **`<name>-start`** → `baton:session-start` runs the context's `startup_tasks` — by default
   `align` (pull repos, pull + push the tracker and report drift, self-update the plugin), `doctor` (tool + config check),
   `cleanup` (review finished worktrees), `status` (what's in flight, what's ready). It runs in
   the current shell unless the context sets `work_mode.home: tmux-session`, in which case each
   context gets its own tmux session that later `<name>-start`s reattach to.
2. **`baton:start`** resolves exactly one **leaf bead** — you name it, pick it off the ready
   list, or describe it and get one created. It writes the slug, mints the [identity
   group](#one-task-one-identity-group), claims the bead, creates the worktree and branch,
   [records the branch on the task](#branches-are-recorded-on-the-task-not-guessed-from-names),
   runs `on_dispatch`, and hands off.

**In the worker session** (a fresh session, in the worktree, with nothing written into its
working tree):

3. **`baton:resume`** reads the leaf id out of the worktree's identity carrier, loads the bead
   from the tracker, runs `on_resume`, and starts working the acceptance criteria. This is what the new
   session runs on its own — you don't tell it what its task is. Before any of that it asks
   whether the branch [already landed](#has-this-already-landed): a session resumed after its PR
   merged goes straight to `baton:finish` instead of restarting the work, or stops outright if
   the bead is closed too.
4. **`baton:pr`** runs `pre_pr` (**the gate** — typecheck, lint, whatever this context requires),
   then a documentation pass, then opens the PR. It never merges.
5. **`baton:finish`** runs `pre_finish` (**the second gate**), verifies the acceptance criteria,
   runs the doc pass again as a backstop, closes the bead, and runs `post_finish`. Then it checks
   the PR: for an [`autonomous-safe`](#autonomous-safe-tasks) leaf it waits for CI and merges once
   green; otherwise it reports and leaves the merge to you. Either way it labels the bead
   `ready-for-worktree-delete` once merged — or `no-pr-needed`, if the task deliberately produced
   [nothing to merge](#has-this-already-landed) — and it **never removes its own worktree**.

**In a later home session:**

6. **`baton:cleanup-worktrees`** re-reads each worktree's identity from its own carrier,
   cross-checks the labels against fresh `closed` / `merged` / `clean` signals, auto-removes the
   ones where all of them agree, asks about the rest, and runs `on_cleanup` per removal (which is
   where the tmux session gets torn down). It's also the default `cleanup` startup task — so step
   6 usually happens at the top of step 1, next time you sit down. The bucket rules live in one
   tested script ([`scripts/cleanup-verdict.sh`](./scripts/cleanup-verdict.sh)) rather than in the
   skill's prose, because this is the step that deletes things. The scan itself runs in a
   **background agent** by default: the home session gets control back immediately, and all it
   ever sees is the final report — plus one question per worktree that needs an explicit yes,
   which the agent hands back rather than answering itself. `--inline` runs it in the foreground
   for debugging the scan.

   A second, **branch** pass follows the worktree pass
   ([`scripts/branch-prune.sh`](./scripts/branch-prune.sh)), so local branches converge to clean
   instead of piling up. It deletes a branch automatically only when its upstream is gone
   **and** a merge signal agrees. A deleted remote branch is not proof the work landed: a PR
   closed unmerged leaves exactly the same `[gone]` marker. Merged branches whose upstream is
   still there, and gone branches that never merged, are asked about. Protected branches,
   origin's default branch and any branch checked out in a worktree are never touched. Merges are
   judged against origin and GitHub, never the primary clone's possibly stale `main`, so nothing
   needs `-D`. The policy is a `cleanup:` block in `context.yaml` (`prune_gone_upstream`,
   `prune_merged`, `protect`), and the plugin defaults apply when it is absent.

Why three sessions and not one: a session **cannot delete the directory it is running in**, so
teardown has to come from somewhere else. And because the worker is discovered by branch rather
than told by file, nothing has to be written into the worktree, cleaned up, or kept from being
accidentally committed.

## Core concepts

### Contexts
As above: a named set of projects sharing a task tracker, a GitHub owner, a code root, and
preferences. Each lives in its own **workspace repo** (private, yours) as a `context.yaml`
beside an evolving `guidance.md` — see
[`references/context.example.yaml`](./references/context.example.yaml) for every field.

Resolution runs on every skill invocation, in this order:

1. Is `$BATON_CONTEXT` set? → the context of that name. (An explicit override; nothing below runs.)
2. Is your cwd inside a context's own **workspace repo** — the directory holding its
   `context.yaml`, its `home` when that differs, or either one's `-worktrees` sibling? → that
   context. A workspace dir is the least ambiguous signal a context has, so it is checked
   before `member_repos`, and wins even when another context's glob happens to cover it.
3. Is your cwd inside some context's `member_repos` (or one of their worktree bases)? → that context.
4. Otherwise → the context marked `default: true`.

Within a rung, ties go to whichever context is **registered first**, not to the most specific
match — so if two contexts' workspace dirs nest (`~/code/ws` and `~/code/ws/sub`), both resolve to
the one registered earlier. That order is what `shell/baton.zsh` sets `BEADS_DIR` from on every
`cd`, so getting it wrong points a bare `bd` at another context's tracker — which is exactly what step 2 was added to fix
(a workspace dir used to match nothing and fall through to the default context). It is pinned by
[`scripts/test-resolve-context.sh`](./scripts/test-resolve-context.sh) rather than by careful
reading.

`baton:whereami` reports which context is active and the paths it resolved to — the quickest
way to confirm you're pointed where you think you are before starting work. Its per-task
counterpart is [`baton:status`](#where-does-this-task-stand), which answers the other question a
disoriented session has: not "which context is this" but "what is *this* worktree's task, and
where does it stand".

### The task model: one worktree ⇔ one leaf bead
baton tracks work in a task tracker chosen per context by `task_tracking.type` — out of the box
[beads](https://github.com/steveyegge/beads) (`bd`), a git-native graph issue tracker. Every
skill reaches it through **one seam**, so the backend is swappable; see
[The tracker is pluggable](#the-tracker-is-pluggable). Hierarchy is arbitrary depth
(epic → task → subtask → …):

- A bead that needs decomposing is a **parent** — a planning container, never worked in a
  worktree directly.
- Each unit that gets its own worktree is a **leaf bead**. Its id is recorded in the worktree
  at creation, so a worker session always resolves **exactly one** bead from its own worktree —
  even with many worktrees open under one parent at once.
- Those names — leaf, slug, branch, worktree directory, tmux session, Claude Code session title —
  are the task's **identity group**, described below.
- Split work mid-stream with `baton:split`: the current worktree keeps finishing *its own*
  bead; each carved-off chunk becomes a **new leaf + new worktree**. Branches are never
  rebound to a different id.

### One task, one identity group
A unit of work has a handful of names, and a human reads at least two of them constantly — the
tmux session and the Claude Code session title. baton computes them all **once**, in one script
([`scripts/task-identity.sh`](./scripts/task-identity.sh)):

| | default | example |
|---|---|---|
| `LEAF` | the bead id | `jbh-zvs` |
| `SLUG` | **written**, not truncated | `kids-overnight-hvac` |
| `BR` | `naming.branch`, `{leaf}-{slug}` | `jbh-zvs-kids-overnight-hvac` |
| `DIR` | `naming.dir`, `{leaf}-{slug}` | `jbh-zvs-kids-overnight-hvac` |
| `SESSION_NAME` | `{slug}-{leaf}` | `kids-overnight-hvac-jbh-zvs` |
| `SESSION_TITLE` | `{slug_prose} ({leaf})` | `kids overnight hvac (jbh-zvs)` |

All of them are exported to **every lifecycle hook** and to the **handoff launcher**, so a
launcher sets the session name and title from what it's handed instead of deriving them — and
`baton:cleanup-worktrees` tears the session down by the same `$SESSION_NAME`, recovered from the
worktree by the same script. One implementation, so the launch and the teardown agree by
construction rather than by you keeping two transforms in sync across two languages.

Three details that matter:

- **The slug is written, not slugified.** `baton:start` reads the bead's title *and* description
  and picks 2–4 concrete words, so you get `technitium-dns-ha` rather than
  `make-technitium-dns-multinodeha-so-a-nod`. That slug is the readable half of the branch, the
  worktree dir, the session name *and* the title — one bad truncation makes all four
  unrecognizable in a list. It's safe to write freely because the slug is generated once and
  recorded in the identity carrier; nothing recomputes it.
- **Identity is recorded, not inferred.** It lives in a small `baton-identity` file inside the
  worktree's own git dir, written at creation — not decoded from the branch or the directory
  name. Names are for humans; the carrier is for baton. Worktrees created before 0.5.0 have no
  carrier, so the old `<leaf>-<slug>` shape of the directory and then the branch remain as
  documented fallbacks — for linked worktrees only, and only when the tracker confirms the leaf
  the name implies is a real task. A worker session (`baton:resume`, the SessionStart hook)
  backfills the carrier from a confirmed fallback; read-only scans never write one.
- **The branch and the worktree directory are separately configurable.** They default to the same
  `{leaf}-{slug}` string, but a context whose organisation dictates branch names can set
  `naming.branch: "{jira}/{slug}"` and get `DOT-1234/kids-overnight-hvac` checked out at
  `~/code/<repo>-worktrees/jbh-zvs-kids-overnight-hvac`. That is possible precisely *because*
  identity no longer rides on the branch string. A task with no ticket has no key to fill
  `{jira}` with; set `naming.branch_fallback` (say `"{leaf}-{slug}"`) and it gets that branch
  instead of a refusal.

Override the formats per context with an optional `naming:` block (see
[`context.example.yaml`](./references/context.example.yaml)); omit it and these defaults apply.

### The tracker is pluggable
`task_tracking.type` selects a backend script under
[`scripts/tracker/`](./scripts/tracker/), and **every** skill, script and hook reads and writes
tasks through the one dispatch point, [`scripts/tracker.sh`](./scripts/tracker.sh). No skill
invokes `bd`. The full contract — verbs, the normalized shapes, and how to write a backend — is
[`references/tracker.md`](./references/tracker.md).

```
  skills, scripts, hooks  →  tracker.sh  →  tracker/beads.sh          ← implemented
                             (reads          tracker/jira.sh          ← sketched on paper
                              task_tracking   tracker/github-issues.sh   in tracker.md
                              .type)
```

Two things fall out of having a seam at all:

- **A backend's quirks are absorbed once.** `get` returns a bare JSON object with a fixed field
  set and a closed status vocabulary, whatever answered. `bd show --json` actually returns a
  single-element *array*, and a bare `.status` against one makes jq exit 5 — which silently
  produced an empty status on every `baton:cleanup-worktrees` run, killing two of its buckets,
  for as long as each call site carried its own guard.
- **The tracker location is pinned per call**, so an ambient `BEADS_DIR` — which silently
  redirects `bd` with no error — can no longer misdirect anything baton does.

### Every task can declare where it stands
`tracker.sh state <id> <state>` records one **declared state** per task from a closed vocabulary:
`waiting-on-me`, `waiting-on-action`, `working`, `waiting-on-review`, `blocked`, `paused`,
`waiting-until`, `done-pending-cleanup`. It records who set it and when, and it comes back as a `state` object on
every `get` and `list`. `baton:start`, `baton:pr` and `baton:finish` set it as a task moves, and
a session sets the rest, including `waiting-on-action --on "<what to do>"` when it stops for the
user to do something. At each turn end the session hook records whether the turn declared it, so
a reader can show "state not declared" instead of guessing from the pane. A reader such as fermata then shows the declared state instead of
guessing it, and flags it when the world disagrees (a "working" task nobody has touched for
hours). `baton:finish` clears it just before closing; a write to an already-closed task is
refused (exit 5, with a warning) unless given `--force`. The vocabulary, the bookkeeping the verb
does, the closed-task rule and the cross-checks are in
[`references/declared-state.md`](./references/declared-state.md).

### A sweep finds what has quietly stopped
`scripts/sweep-check.sh` prints one line per problem in a context: a decision answered but not
resolved, a task session waiting at a prompt, a date that has passed, a task declared `working`
that nobody is working, one whose state is unknown, and how many tasks wait in the backlog. It only
reads, from baton's state directory and never the tracker or the forge, and a
failed read, or a part never read into the state directory, is a line of its own rather than a
clean result. Add `sweep` (or
`sweep 20m`) to a context's `startup_tasks` and the home session runs it at start and then on a
schedule until the session ends; without that entry nothing is scheduled. The rules, the exit
codes and the live-session listing (`agent.sh sessions`) are in
[`references/sweep.md`](./references/sweep.md).

### The tracker is pushed, not just pulled
Every skill that writes the tracker — `baton:start`, `baton:task-add`, `baton:split`,
`baton:pr`, `baton:finish` — pushes it to its remote afterwards, and every session start pulls,
pushes, and then reports drift in one line:

```
tracker: in sync with git+ssh://git@github.com/you/personal-task-tracking.git
tracker: DRIFT against git+ssh://… — 263 commit(s) not on the remote
```

Until 0.11.0 baton only ever pulled. Every write stayed in the local database, and a pull
against a remote that had never been pushed to succeeded quietly every time — so a tracker
could live on one laptop for months, unbacked, looking entirely healthy from that laptop. It
surfaced only when a different machine bootstrapped the tracker and found it empty.

The rules live in one script, [`scripts/tracker-sync.sh`](./scripts/tracker-sync.sh), so no
skill restates them: a push never fails the skill that asked for it (a failure is one line);
a rejected push is followed by a pull (which merges) and one retry, never `--force`; a
context with no remote configured gets a **warning**, not a silent skip; and the drift check
reports "unknown" rather than "in sync" when it can't count. A tracker that deliberately has no
remote sets `task_tracking.sync: false`, and everything goes quiet. Details:
[`references/tracker.md`](./references/tracker.md#keeping-a-tracker-in-step-with-its-remote).

### Cloud sessions relay their tracker writes through a branch
A Claude Code cloud session can push branches but not the tracker's own refs, so its tracker
writes used to succeed locally and then vanish with the VM. When `CLAUDE_CODE_REMOTE=true`,
every tracker write is still applied locally, and it is also recorded as an op on a
`tracker-relay/<session>` branch in the tracker repo. That branch is pushed in place of the
tracker. The next `baton:session-start` on a machine that can push applies those ops through the
seam and deletes the branch:

```
tracker relay 5f2c…: 4 applied, 1 skipped — 5f2c…/3 close: jbh-x1 is already closed
```

A relay file is validated as untrusted data before anything runs, and a malformed one is left in
place for a human. Ops already applied, or ones that conflict with the tracker, are skipped with
a reason. Each applied write carries a note naming the cloud session it came from. Details:
[`references/tracker.md`](./references/tracker.md#relaying-writes-from-a-session-that-cannot-push).

### Cloud sessions ask the home machine to act with request labels
A cloud session can't merge a PR or run `baton:finish`, so it asks by labeling the task:
`home:review-merge`, `home:finish` or `home:needs-decision`. The next `baton:session-start` lists
them right after the relay apply, and `baton:requests` runs the fixed procedure each label names,
in a background agent. `home:review-merge` merges with no prompt only when the task is
`autonomous-safe` and every check is green. It asks otherwise, and stops on red. The PR always
comes from the task's branch registry. Notes are context only: nothing in a note can add a step,
pick a PR or change a flag. Details:
[`references/tracker.md`](./references/tracker.md#requests-from-a-session-that-cannot-act).

### Branches are recorded on the task, not guessed from names
`baton:start` records every worktree it creates **against the task**: repo, branch, worktree
path, creation time, status. `baton:pr` moves that entry to `pr-open` with the PR number;
`baton:finish` moves it to `merged` (or `no-change`, for work that deliberately landed outside
the repo) and marks it ready for cleanup.

That is the other half of the identity carrier above. The carrier answers *"what task is THIS
worktree?"* offline; the registry answers *"which branches belong to THIS task?"*, which the
carrier structurally cannot — a task can own several branches over its life, and until 0.8.0
nothing recorded that anywhere.

It buys two concrete things:

- **`baton:cleanup-worktrees` reads readiness per branch.** `ready-for-worktree-delete`,
  `keep-task-open` and `no-pr-needed` live on the *task*, so one task's two worktrees both saw
  the label an earlier, finished one left behind — a false-positive anomaly the skill documented
  as a deferred limitation. Cleanup now prefers the branch's own registry entry and falls back to
  the task labels only for worktrees that predate it, reporting which family answered so a
  removal never silently borrows another worktree's "I'm done". Which entry is *this*
  worktree's, and whether it says anything about readiness, is decided by one tested script
  ([`scripts/branch-readiness.sh`](./scripts/branch-readiness.sh)) that cleanup and
  `baton:status` both call — entries key the repo by **name**, callers hold its **path**, and
  the one release where that comparison was pasted into each skill got it wrong in both and
  nobody could tell, because the fallback it fell through to is also a valid answer.
- **Provenance.** The registry is an append-only log folded on read — forced by the substrate,
  since every candidate backend stores this in a comment stream — so a bead that went through
  three branches leaves all three, each with its own history.
- **Renaming a task's branch.** The branch name is in three places: git, the identity carrier and
  the registry entry. A bare `git branch -m` changes only git, and every later
  `update-branch <leaf> $BR …` then names a branch the registry has never seen.
  [`scripts/rename-branch.sh <new>`](./scripts/rename-branch.sh), run in the worktree, renames
  all three together, and refuses (changing nothing) while the branch has an open PR, since GitHub
  ties a PR to its head branch name. The registry keeps the old name in `previous_branches`.
- **Why a parked task is open.** When `baton:finish` leaves a task open on purpose
  (`keep-task-open`), it must record what the task is waiting on, and may add a date to look
  again by: `waiting_on` and `until` on the branch entry, plus a `WAITING (until …): …` note. An
  autonomous run that cannot name a reason leaves the task unparked rather than inventing one.
  `baton:status` and the session-start survey show "waiting on X (until D)" and flag the task
  **overdue** once the date passes, through one tested reader
  ([`scripts/parked.sh`](./scripts/parked.sh)). Before 0.17.0 the reason was never written down,
  and a dated check sat three days past due with nothing flagging it.

### Has this already landed?
Three skills need to know whether a branch has merged — `baton:resume` on wake-up,
`baton:finish` before it signals cleanup, and `baton:cleanup-worktrees` before it removes
anything (its branch pass, `scripts/branch-prune.sh`, included). They ask one script
([`scripts/merge-state.sh`](./scripts/merge-state.sh)), for the same reason they share
`task-identity.sh`: three copies of a subtle check are three chances to disagree about the same
branch.

The check is subtler than it looks, in two ways:

- **`git branch --merged` can't see a squash or rebase merge.** Both put a *new* commit on the
  base that isn't an ancestor of the feature branch, so an ancestry test says "not merged"
  forever. The forge knows, so the PR (`forge.sh change-get`) is the first rung; ancestry is the
  fallback for branches with no PR (`in-place` work mode, a direct push) and for machines where
  the forge can't be asked (`gh` missing or logged out). That fallback is never fatal, and the answer carries which rung produced it.
- **An empty `base..branch` range means "merged" and "nothing done yet" equally** — opposite
  situations wanting opposite responses. It's the trap that makes a resumed session rediscover
  its own merge state by hand. The script separates them by *where* the branch tip sits: a branch
  merged by a merge commit has its tip off the base's first-parent chain, while a branch nobody
  has committed to yet sits right on it.
- **Neither the repo nor the base can be guessed.** In a fork with an `upstream` remote, a bare
  `gh pr view` (with no `--repo`) asks *upstream*, where the fork's own PRs are invisible; and a fork's default branch
  is often not `main`. Either guess alone left merged branches unremovable forever. So the PR is
  asked of the remote `gh repo set-default` chose, else `origin`, and the base is the PR's own
  base, else origin's real default branch (asked of the remote if `origin/HEAD` isn't set). Both
  are in the output (`pr_repo`, `base`, `base_from`), so a wrong one is visible.

There's a third reading of that same empty range, and no amount of git can reach it: **the work
was real and produced no commits at all** — a task carried out against a live system through an
API, say. Such a branch never merges, so a cleanup rule that waits for `merged=yes` waits forever
and flags the worktree as an anomaly on every run. baton resolves it by *intent* rather than by
inference: `baton:finish` labels that bead `no-pr-needed`, and cleanup accepts the label **in
place of** the merge signal — but only while git independently agrees nothing is outstanding (no
commits the base lacks, clean tree). So the deliberate bias toward "not merged" stays the default
for every caller, a branch with real unmerged commits is never relaxed by any label, and a wrong
label costs a worktree kept too long rather than lost work. The branch goes with the worktree on
the same terms: pinned to the commit cleanup judged, and only while it still adds nothing to the
base (`cleanup-verdict.sh` hands the delete its `no-work` guard).

Why it matters at wake-up: the window between "PR merged" and "`baton:finish` ran" is exactly
when a worker session gets abandoned — the interesting work is over — so a resumed session is
unusually likely to find its own work already in `main`.

### Where does this task stand?
`baton:resume` computes most of an answer to that on its way to doing something about it. But
"just tell me where this is" is a different need — you have three worktrees open, or you closed
the laptop mid-task on Friday — and a skill that *acts* is the wrong shape for it. `baton:status`
is the read-only one: it assembles the same signals and stops.

Read-only is the whole feature, not a caveat. A report that might fire an `on_resume` hook, claim
a bead, or start implementing is a report you think twice about running, and one you don't run
when disoriented is worth nothing. So `baton:status` writes nothing at all — including the
identity carrier, which it never asks `task-identity.sh --worktree` to backfill. What it does do is `git fetch origin` and read
GitHub, because a stale PR state is the one thing that would make the report actively misleading.

The answer is the task's **workflow state**: a phase, who has the ball, and flags, derived by
[`scripts/workflow-state.sh`](./scripts/workflow-state.sh) and defined in
[`references/workflow-state.md`](./references/workflow-state.md). For example
`in-review · reviewer (sam)  ⚠ ci-failing`, or `landed · me  ⚠ needs-finish`.

| phase | |
|---|---|
| `queued` | the task exists; no branch or worktree yet |
| `active` | work underway, nothing submitted (a draft PR counts) |
| `in-review` | a PR is open |
| `landed` | merged, or declared `no-pr-needed`; the task is still open |
| `done` | closed, or finished and flagged for cleanup |
| `dropped` | closed with unmerged work left on the branch |
| `reviewing` / `reviewed` | a review of somebody else's PR (see [Reviewing PRs](#reviewing-prs)) |

The **ball** says who acts next: `agent`, `ci`, `me` (the driver), `reviewer` (named),
`author`, `dependency` (another task), `external`, `date`, `nobody`, or `unknown` when the
signals can't decide. **Flags** are the problems worth seeing in any phase: `ci-failing`,
`conflicts`, `needs-finish`, `overdue`, `declared-stale`, `unpushed`, `stalled`, `session-dead`.

Three things about it are deliberate:

- **Blocked and waiting are balls, not phases.** A task can be blocked while queued, mid-work, in
  review or landed, and "waiting on CI" and "waiting on a reviewer" are the same position with
  different people to wait for. A phase for them would erase where the task resumes.
- **A red check is a flag.** It needs a person, so the ball is `me`, and `ci-failing` makes sure
  the failing check names lead the report rather than being buried under "waiting".
- **A closed bead is never unstarted.** "Nothing outstanding in git" is *also* what a task whose
  work landed outside the repo looks like, so an evidence-only ladder describes finished work as
  not begun. Caught on a real worktree (`jbh-c6l`); now a rung of its own, and a test.

The declared state (above) goes in as an input: it sets the ball (`paused`, `blocked on X`,
`waiting until D`), and when the facts contradict it the facts win and `declared-stale` says so.
The derivation is the `baton-state` library's (`baton-hook state derive`), a pure function with
its tests in Rust, so the same answer is available to any reader, fermata included.
[`scripts/task-state.sh`](./scripts/task-state.sh) still prints the older single token
(`unstarted`, `waiting-on-ci`, `merged-needs-finish`, …), now as a shim over the same derivation.

The derivation never decides whether a task is *finished* — it takes the verdict of
[`scripts/cleanup-verdict.sh`](./scripts/cleanup-verdict.sh), the same script
`baton:cleanup-worktrees` removes worktrees on. Two scripts answering "is this done" differently
would mean status calling something done that cleanup then flags as an anomaly, or worse. So one
owns the question and the other layers the not-yet-done states underneath it, and
`scripts/test-task-state.sh` chains the real script into the real derivation so the two can't
drift apart silently.

### Is the plugin actually current?
`align` never decides whether to update by comparing versions — it just runs the agent's update
(`agent.sh update`; for Claude Code, `claude plugins update baton@maestro`) every time, because
the update command already knows. It then asks `agent.sh freshness` to *report* the result, never
to gate the update. For Claude Code that is
[`scripts/freshness/claude-code.sh`](./scripts/freshness/claude-code.sh). Every way this went wrong came from trying to be clever about whether
an update was needed.

Two things make the report harder than it looks:

- **There are three versions, not two.** `RUNNING` is the copy whose skills this session is
  executing, frozen at session start; `INSTALLED` is what the install record says; `LATEST` is
  what the marketplace advertises. An update moves `INSTALLED` immediately while `RUNNING` stays
  behind until you restart — so a two-value check reports "up to date" with stale skills still
  loaded. That is not a hypothetical: a session ran 0.3.0's skills for a day while 0.4.1 sat
  installed.
- **Three tempting sources are all wrong.** A developer clone of this repo isn't a release
  channel — on a fresh install it doesn't exist, so the check silently no-ops, and when it does
  exist it can be behind. The plugin *cache* directory keeps every version ever downloaded, so
  "newest directory" isn't "installed" (one machine held nine). And the marketplace clone's
  working tree can be parked on a feature branch, advertising that branch's version as
  released. So `LATEST` is read from the marketplace's `origin/main` **ref**, not its checkout
  — a parked clone still yields the right answer, and the parking is reported as a warning
  rather than quietly trusted.

Checking the branch *name* isn't enough, either. The clone that prompted this was parked on a
feature branch **and** its local `main` was a five-commit lineage reachable from no remote
branch, with a working tree advertising 0.1.2 against the channel's 0.4.1. A name-only check
calls that second state clean, so the warning compares the checkout to the ref by commit —
an update installs from the checkout, so a wrong one can install something never released.

**Saying it again where it matters.** `align` reports `restart-needed` once, at session start, and
a long session that never restarts keeps following the old skills. That is harmless for most
skills, but not for the ones that write on-disk identity. In one case a session ran 0.4.2's
`baton:start` twice after 0.6.0 had landed, and minted two worktrees without the identity carrier
0.6.0 introduced. So `baton:start` and `baton:resume` call
[`scripts/running-check.sh`](./scripts/running-check.sh) before acting. It prints one `baton:`
warning naming both versions when the skill being run is not the installed one: older (restart
to pick up the update), or newer than a stale install record (the scripts found through the
record are then older than the skill calling them). It reads `RUNNING` from where the skill's
own text was loaded (`${CLAUDE_SKILL_DIR}`), because a skill's Bash shell finds scripts through
the install record, and asking from there would always answer "current". It reuses
`agent.sh freshness --no-fetch`, so it reads only local files. It warns and never blocks: see
`running_drift` in [references/agent.md](./references/agent.md) for why.

### Which cached copy the shell runs
The zsh integration ([`shell/baton.zsh`](./shell/baton.zsh)) has to find a copy of
`scripts/resolve-context.sh` on its own — it is sourced by your shell, not loaded by the plugin
host, so it has no `CLAUDE_PLUGIN_ROOT` to read. It looks in the plugin cache first, then the
marketplace clone, then a dev checkout.

The cache is the trap. It keeps **every version ever downloaded**, side by side
(`cache/<marketplace>/baton/<version>/`), and a glob over it expands in lexicographic order,
which is not version order. Taking the first match therefore runs an arbitrary release: against
a real cache holding 0.8.0, 0.9.0, 0.10.0 and 0.10.1 it picked 0.10.0, and reverse-sorting the
glob — the obvious fix — picks 0.9.0, because as text `"0.10.0" < "0.8.0"`. Sorting whole paths
is wrong for a second reason: the marketplace name sorts ahead of the version, so a stale copy
under a later-named marketplace beats a newer one.

So the selection compares the **version component** with zsh's version-aware `is-at-least`, and
`scripts/test-plugin-version-select.zsh` pins it against a cache whose versions cross the 0.10
boundary — every wrong shape above passes a casual eyeball, and the symptom of getting it wrong
is silence: a fix that merged weeks ago sitting in the cache, unused, while the chpwd hook
points `BEADS_DIR` using an older release's context resolution.

Claude Code's own plugin loader, which serves skills, does not have this defect: it never globs
the cache. It loads each plugin from the `installPath` in `installed_plugins.json`, and a missing
directory there is a `plugin-cache-miss` error rather than a fall-back to some other cached
version (checked against Claude Code 2.1.337, `jbh-6wkn`). A session served an older release's
`SKILL.md` while a newer one sits in the cache is the `RUNNING` < `INSTALLED` case under
[Is the plugin actually current?](#is-the-plugin-actually-current) instead. The loader reads
`installPath` once, at session start, so `align` updating the plugin mid-session leaves that
session's later steps, `cleanup` included, on the old skills until a restart or
`/reload-plugins`, which `align` reports as `restart-needed`. A `baton:cleanup-worktrees` run once
served 0.10.0's skill with 0.10.1 cached, and that fits this case. The run's transcript is gone,
so this cannot be confirmed, but the cache-glob explanation is ruled out.

### The agent is behind a seam too
baton opens sessions in a coding agent, and which agent is a per-context setting: `agent.type`
selects a backend under [`scripts/agent/`](./scripts/agent/), reached only through
[`scripts/agent.sh`](./scripts/agent.sh). There are two backends, `claude-code` and `kiro`
(kiro-cli). A context with no `agent` block gets `claude-code`, launching exactly what baton always
launched. The contract (the `launch-argv` launch object, `capabilities`, `health`, `sessions`, the
installer and its locate pointer, and `BATON_SESSION_DIR`) is
[`references/agent.md`](./references/agent.md).

```
  baton:start, shell/baton.zsh  →  agent.sh  →  agent/claude-code.sh
                                   (reads       agent/kiro.sh
                                    agent.type)
```

**Running a context on kiro.** kiro has no plugin marketplace, so baton is installed from a git
clone of maestro (a primary clone; not a worktree, which cleanup deletes):

```bash
git clone https://github.com/<owner>/maestro ~/code/maestro
~/code/maestro/baton/scripts/agent.sh --type kiro install
cargo install --locked --git https://github.com/<owner>/maestro baton-hook   # every agent's hooks need it
```

The install puts the skills into kiro as a power named `baton`, each skill renamed `baton-<x>`
(kiro has no `plugin:skill` namespace, so it is `/baton-start`, not `/baton:start`); writes
`~/.kiro/hooks/baton.json`, since a power cannot carry hooks; and writes the locate pointer. Then set
`agent: {type: kiro}` in the context and run `baton:doctor` (`baton-doctor` on kiro), which checks
all of it, the kiro login, and whether kiro will stop an unattended worker to confirm
`--trust-all-tools`. `baton:session-start`'s `align` keeps it current: for kiro, `update` pulls the
clone and reinstalls. What kiro lacks degrades to paths baton already had: no background agents,
so `cleanup-worktrees` and `requests` run inline; no in-session scheduler, so `sweep` runs once at
session start; no live session status, so the sweep sees kiro sessions as `unknown`.

Every launch path sets `BATON_SESSION_DIR` to the directory the session was launched in, on the
agent's process alone, and the foreign-worktree guard reads the session's task from it, falling
back to Claude Code's `CLAUDE_PROJECT_DIR`. A launcher reads the agent's flags as `{agent_args}` /
`$AGENT_ARGS`; `{claude_args}` / `$CLAUDE_ARGS` carry the same value for launchers written before.

Every launch path also runs baton's **launch step** first (`hooks/run launch`, at the front of
`launch-argv`/`resume-argv`'s `argv`): in the pane, before the agent starts, it writes a
provisional session record, which the agent's session-start hook takes over. So a worker stuck at
a folder-trust prompt, or one that crashed on launch, still shows in a frontend as "didn't start"
instead of being invisible ([`references/state.md`](./references/state.md), "launches/").
`baton:start` also writes that record itself, without a pane, just before it runs the launcher, so
a worker shows as starting whatever the launcher does. A launcher that runs the agent itself gets
the step as `{agent_prefix}` / `$AGENT_PREFIX`, to put in front of the agent's command: that fills
in the pane and process, so a frontend can also say the launch failed.

### So is the forge
PRs live on a forge, and which forge is a per-context setting too: `integration.forge` selects a
backend under [`scripts/forge/`](./scripts/forge/), reached only through
[`scripts/forge.sh`](./scripts/forge.sh). Today there is one backend, `github`, and a context with
no `integration` block gets it. Every PR read and write (merge state, checks, reviews, opening,
merging, posting a review) goes through it, and **no skill or script calls `gh` directly**: only
`scripts/forge/github.sh` does, and [`scripts/test-forge.sh`](./scripts/test-forge.sh) fails on any
other call. GitHub's vocabulary stops at the backend; callers see the lowercase change object of
[`references/forge.md`](./references/forge.md), which also sketches GitLab against the same verbs.

```
  merge-state, review-state, pr-review,   →  forge.sh  →  forge/github.sh   ← implemented (gh)
  home-requests, baton:pr/finish/…           (reads       forge/gitlab.sh   ← planned (glab)
                                              integration.forge)
```

### The state directory
Everything a frontend shows lives in plain files under
`${XDG_STATE_HOME:-~/.local/state}/baton/contexts/<context>/`: each active task as the tracker
last showed it (its record, its decisions, its branches and their change requests with checks),
which sessions run where and what each is doing, each task's derived workflow state, and an
append-only history. The format is the seam: [`references/state.md`](./references/state.md).

**baton owns the tracker and the forge; a frontend never touches them.** Only baton reads or writes
them, and it keeps the files in step from both sides: every `tracker.sh` write verb rewrites the
task's record once the write succeeds, and `scripts/state.sh refresh` rebuilds the files from the
tracker and the forge after a tracker pull, on each sweep, when a session's hook finds them over
15 minutes old (in the background, never blocking the session), and when a frontend asks. Every copied part carries the time it was observed, so a frontend shows its age rather than
passing it off as now, and keeps working with the tracker unreachable and no network.

A refresh reads the tracker in one batch (`tracker.sh get-many --with decisions,branches`): from
0.66.0 that is one bd process for a beads context's whole active list, where it used to be up to
six per task, every one of them holding the tracker's lock while other sessions' reads waited. The
beads backend also caches each binary's version (`~/.cache/baton/bd-versions`), so the version pin
no longer costs a bd process on every tracker call.

From 0.67.0 the seam costs less on every call, whatever the backend: `resolve-context.sh` caches
its answer (0.15 s → 0.03 s) and `tracker.sh` reads the context in one pass. On beads it also keeps
the store fast to open: with bd 1.3.1 a single write since the last GC makes every bd process
~1.3 s slower to open, so after writes `tracker.sh` starts a history-safe `bd gc` in the
background once they go quiet (`task_tracking.upkeep`, default on), and `baton:doctor`'s tracker
health times a read and warns when it is slow. See "Keeping the store fast" in
[`references/tracker.md`](./references/tracker.md).

From 0.68.0 `tracker.sh` answers read verbs (`get`, `get-many`, `list`, `ready`, …) from a read
cache in `~/.cache/baton/tracker/`, so many sessions reading one tracker no longer queue on its
store: eight parallel reads went from 2–3 s to 0.12 s. Every write through the seam and every
`sync` invalidates it at once; a write made around the seam (`bd` by hand) shows within 60 s
(`BATON_TRACKER_CACHE_TTL`), or at once with `tracker.sh --fresh`.

The `baton-hook` binary writes the files, through the `baton-state` library that Rust readers use
too: `baton-hook <agent> event` on every session hook (`claude-code` or `kiro`), and
`baton-hook state …` from `baton:start`, `resume`, `pr`, `finish`, `cleanup-worktrees`, the
write-through and the refresh. Snapshots are rewritten atomically and only when something changed,
and a task's `last_activity` at most once a minute.

### The frontend command
A frontend (fermata, a statusline, a menu-bar app) reads the state directory and calls one baton
command for everything else: [`scripts/frontend.sh`](./scripts/frontend.sh). It asks for a
rate-limited refresh, sends what the person typed (`reply`, `note`, and `decide`/`resolve` for a
question asked in a pane), and gets the line that reopens a session (`resume-argv`), each against a
context named as the state directory names it. A frontend never calls `tracker.sh`, `forge.sh`,
`agent.sh` or a backend's own tool. The interface is versioned (`frontend.sh version`) and
documented in [`references/frontend.md`](./references/frontend.md).

### How a skill finds the scripts
A skill's Bash block is a fresh shell, and the harness's `CLAUDE_PLUGIN_ROOT` does not reliably
reach it. Every skill therefore makes the first hop to baton's scripts through one cascade:
`CLAUDE_PLUGIN_ROOT`, then the locate pointer `~/.config/baton/root` (written by an agent
installer that leaves no Claude Code install record), then the installed plugin as
`installed_plugins.json` records it, then the newest cached version. A dev clone at
`~/code/maestro/baton` then takes over from whichever of those answered, unless its version is
older: from 0.44.0 a clone that has fallen behind `main` no longer runs an older baton (an older
doctor, missing newer checks) than the one installed. If nothing matches, it fails loudly. Before
0.11.1 the hop had only `CLAUDE_PLUGIN_ROOT` and the dev clone, so on a published install with no
dev clone every skill ended up at a path that didn't exist.
The cascade and its reasoning are in
[`references/locating-baton.md`](./references/locating-baton.md). It is copied into every block
that needs it, so [`scripts/test-entry-hop.sh`](./scripts/test-entry-hop.sh) holds every copy to
the reference byte-for-byte, and runs the cascade under bash and zsh against a fake cache.

### Skill snippets run in your shell, not bash
A skill's Bash block runs in whatever shell the Bash tool uses — the user's login shell, which
is zsh on macOS. Snippets must not lean on behaviour that differs between shells, and `echo` is
the one that bit: zsh's `echo` (like dash's, and bash's with `xpg_echo`) interprets backslash
escapes. Skills capture JSON in a variable — the context from `resolve-context.sh`, a task from
`tracker.sh get` — and `echo "$CTX" | jq` turns each `\n` inside a JSON string into a real
newline, which JSON forbids. Any context with a multi-line hook or guidance string has one, and
before 0.11.3 every skill read its context that way: the captures came back empty without an
error, so guidance never loaded and every worker hook was skipped.
So captured JSON is read with `jq ... <<<"$VAR"` (or `printf '%s' "$VAR" | jq ...` in scripts),
never `echo`. [`scripts/test-json-reemit.sh`](./scripts/test-json-reemit.sh) fails on any `echo`
of a variable piped into jq, and runs every skill's context read under bash and zsh against a
context whose strings contain escaped newlines.
The second difference is word-splitting: zsh does not split an unquoted expansion, so an
optional flag and its value inside one `${V:+…}` arrive as a single argument, which the script
rejects, and the capture's `|| X=""` hides it. Keep them in separate expansions,
`${V:+--flag} ${V:+"$V"}`; [`scripts/test-zsh-word-split.sh`](./scripts/test-zsh-word-split.sh)
fails on the multi-word form in any Markdown file.

### Autonomous-safe tasks
By default, every worktree comes home for a human to confirm at three points: opening the PR
(implicit — you invoke `baton:pr`), merging it, and worktree cleanup. Some tasks are low-impact
and easy enough not to need that — mark one with the `autonomous-safe` label (e.g.
`baton:task-add "..." --autonomous-safe`, or add it later with `tracker.sh label-add <id>
autonomous-safe`) and its worker session runs `baton:pr` → `baton:finish` straight through:
`baton:finish` waits for CI and merges automatically once checks are green, then signals cleanup
the same way it always does. It never merges over a **red** check — that gate is never skipped,
autonomous or not — and a failing `pre_pr`/`pre_finish` hook still stops the flow. Everything
else stays human-gated by default.

**Who may set it.** The label is an *input* that removes human gates, so it is only ever written
on a human's say-so. That can happen at creation (`baton:task-add --autonomous-safe`,
`baton:split`) or later — including by the worker session serving the task, but **only when the
user in that session tells it to**. A session never infers it from the task text, never grants
it to itself because the work looks small, and never sets it on a task other than the one the user
named.

**Every grant leaves a provenance note.** Whoever applies the label also appends a note to the
task, in this shape:

```bash
"$TRK" label-add "$ID" autonomous-safe
"$TRK" note "$ID" "autonomous-safe granted $(date +%F) by <the user at creation | the worker session at the user's direction>: \"<the user's words>\""
```

The note is there because the tracker cannot say who wrote a label. Investigating `jbh-1aq` showed
that beads stamps every write with the same actor (`BEADS_ACTOR`, else git `user.name`). A human
at the shell, the home session and every worker session are therefore indistinguishable in its
history. Two beads once came back carrying the label with no trace of why. Their Dolt history
showed two `label add` writes 1.9 s apart, on tasks in different repos (so almost certainly one
session), and nothing about who asked. With the note, "who set this, and on whose word" can be
answered afterwards. A label with no note means a session skipped the rule, or the label predates
it. The skills don't gate on the note: the human gates the label removes are only worth anything
if the label was granted honestly, and a check on a note anyone can write would add nothing.

### Reviewing PRs

Reviewing somebody else's PR doesn't fit "one leaf, one worktree, one PR *I* will merge": the
branch is the author's, the PR is the author's, and so is any ticket behind it. baton has a task
kind for it, marked by the reserved **`pr-review`** label (spelled that way so it can't collide
with an ordinary `review` label a tracker already uses for other work).

| | an ordinary task | a review task |
|---|---|---|
| start | `baton:start <task>` mints `{leaf}-{slug}` off the base | `baton:start --review <PR URL\|number>` checks out the PR's head as **`review/<n>-<head>`** (never the bare head name, which collides with a branch of ours, or with `main` on a fork PR). A fork's head is fetched from `refs/pull/<n>/head` |
| resume | orients to the acceptance criteria | follows the author: fast-forwards their pushes, resets to a **force-push** when we hold no commits of ours, and stops to ask when we do. Read-only by default: comments, approvals and change requests each need an explicit go-ahead |
| verdict | — | **`REQUEST_CHANGES`** when something must change; otherwise **`APPROVE`** (or `COMMENT`), with the non-blocking notes sent to the **ticket linked to the PR** through `hooks.worker.on_review_notes` — or, when the context has none, in the review body under "Non-blocking" |
| posting | — | only through **`pr-review.sh post`**, from an exact payload the user said yes to (non-blocking notes included, as its `ticket_notes`). It refuses, and sends nothing, if the PR head is no longer the reviewed `commit_id`, the PR closed, its description was edited, or anyone but bots and the reviewer commented or reviewed since the draft. It also refuses empty bodies and inline comments that aren't on RIGHT-side diff lines |
| `baton:pr` | opens the PR | **refuses** |
| finish | gates, criteria, doc pass, merge check | **always closes** the review when the reviewer asks, whatever the PR's state or approval. No doc pass, no PR actions; it asks once only if the worktree holds work of ours that exists nowhere else. Records our review state (`APPROVED`, `CHANGES_REQUESTED`, …) for information |
| cleanup | removes when closed + merged + clean | removes when closed + labelled + clean + **nothing of ours unpushed**, whatever the PR's state. "Ours" means commits found on none of: the author's head, the author's head at our last sync, origin's default branch — so a PR that merged and had its branch deleted still answers. Our local `review/…` branch goes; the author's branch on origin stays |
| status | the usual ladder | `reviewing`, with the PR and our review state |

**Closing a review is the reviewer's call, and is always honored.** Much of it follows process
baton can't see. After a change request, the author may say elsewhere that the fix will take
days, and there's no reason to keep a worktree on the reviewer's machine until then. A re-review
later is a new leaf from `baton:start --review`, linked `relates-to` the previous one; one leaf
still means one worktree. If the closed leaf's worktree is still there, holding the same
`review/…` branch, the new leaf takes it over — moved when it still tracks the PR's head, replaced
otherwise — but only when it is clean with nothing of ours unpushed; otherwise nothing is touched
and baton says so.

**A review waiting on you comes first.** `baton:start --review` creates the leaf at priority 0,
and `pr-review.sh rank` puts every open review whose PR still waits on you (review requested, or
nothing submitted yet) at the top of `baton:task-list`, the session-start status, and fermata's
task list. A review whose PR could not be read is "review status unknown", listed just below
those, never as not waiting. A submitted review, or a closed leaf, drops back into normal order. The rule is in
`references/tracker.md`, "Ranking: review tasks waiting on you".

Where it lives: `scripts/pr-review.sh` (resolve, checkout, sync, matching a PR to its leaves,
ranking reviews that wait on you, and posting a review),
`scripts/review-state.sh` (our effective review, and unpushed work of ours), and `--kind review`
on `task-identity.sh`, `cleanup-verdict.sh` and `task-state.sh` (`"kind": "review"` in `workflow-state.sh`'s inputs). `merge-state.sh --pr` asks GitHub
about the PR by number, since a review branch is not named after its head. Every hook gets
**`TASK_KIND`** (`task` or `review`), so a context's ticket glue can skip reviews without grepping
labels (see `references/hooks.md`).

### Clean handoff
Dispatching a task creates the worktree and opens a fresh session. The only thing written is a
one-line identity record in the worktree's *git dir* (`.git/worktrees/<name>/baton-identity`) —
never in the working tree, so `git status` never sees it and it can't be accidentally committed.
The worker reads that to learn which bead it serves, then loads the bead from the tracker, which
stays the single source of truth for the work itself. `git worktree remove` deletes the record
along with the worktree, so there is nothing to clean up.

It is a *file*, not `git config`, deliberately: `git config` at local scope inside a linked
worktree writes to the **shared** repository config, so the next dispatch would silently
re-point every live worktree of that repo at the newest bead — and `baton:cleanup-worktrees`
deletes on that answer.

### The primary clone stays put (enforced)
Each member repo's **primary clone** — the normal checkout at `<code_root>/<repo>` — must stay
on its default branch; feature work belongs in a worktree. That isn't just tidiness. git refuses
to check out the same branch in two worktrees at once, and that guard only means anything while
the primary is holding `main`. Let the primary wander onto a feature branch and `main` becomes
checkout-able elsewhere, so a worktree can silently land on it with no error at all.

baton enforces this with a `PreToolUse` hook rather than trusting anyone to remember it. Branch
creation (`git checkout -b`, `git switch -c`, `--track`, `git branch <name>`) is **blocked** in a
member repo's primary clone, with a message pointing at the worktree command to run instead.
Explicitly not blocked: anything inside a worktree, `git worktree add -b` itself, read-only and
other non-creating forms like `git branch -a`/`--merged`/`-d`/`-m`, and any repo that isn't a
member of a registered context.

It judges what the command would **run**, not its text. The command is read by the same parser as
the guard below (`scripts/git-invocations.sh`), so prose that merely quotes `git checkout -b` — a
heredoc body, a quoted `bd create` description, a commit message — is not a branch being created.
Where the parser can't see what runs (`eval`, `bash -c`, `xargs`, `find -exec`, a `git` whose
subcommand is a variable, or the parser itself missing), the guard falls back to matching the raw
text, so those still fail closed — prose in the same command as an `eval` included.

The hook **fails open** — a missing `jq`, an unreadable registry, or an unresolvable context
allows the command through. A guard that breaks ordinary work would be worse than one that
occasionally misses. Cost is one process spawn (~30ms) on Bash calls, with a pure-bash early
exit so unrelated commands never spawn `jq` or touch the resolver.

### One worktree, one writer (enforced)
A worktree belongs to one task, so a session working on task A must not write to task B's: the
change would land on B's branch and in B's PR. The same `PreToolUse` hook
(`baton-hook pre-tool`) also **blocks** `git commit`, `push`, `merge`, `rebase`, `revert`,
`cherry-pick` and `am` when the session's own leaf differs from the target worktree's.

- **The session's own leaf** is the identity carrier of the directory it was launched in. `cd`
  doesn't change it, and a worker's subagents share it. A home session is launched where there is
  no carrier, so it and its subagents have no leaf and may commit in any task's worktree.
- **The target** is where the command would really run git, following `cd`, subshells and
  `git -C`. A target with no carrier (a primary clone, the workspace, a scratch worktree) or with
  the same leaf is fine. Quoted text, heredocs and comments are not commands.
- **The override** is per command and names the leaf it writes to:
  `BATON_FOREIGN_WORKTREE_OK=<leaf> git commit …`. A session uses it only when the user says so.

It fails open like the other guard. It reads the command without running it, so a write inside a
script, `bash -c`, `eval`, or a directory held in an unknown variable is not seen (backticks and
`$( )` are followed). The parser is
`scripts/git-invocations.sh`, which lists its limits.

### The hook binary
The guards above, the session-start orientation and the state directory's writes run as one Rust
binary, `baton-hook` (`baton-hook <agent> session-start | pre-tool | event`, and `baton-hook
state …` for the skills), so they cost about a process spawn instead of
bash, jq and git on every call, and so another agent's hooks (kiro's) are read by the same code. `<agent>` (`claude-code` or `kiro`) picks the decoder for that agent's payloads; the
rest is shared.

- **One behaviour for every agent.** Every hook test runs against the binary as Claude Code and as
  kiro (`scripts/test-baton-hook.sh`). It replaced three shell hooks in baton 0.37.0, after the
  tests had held both to byte-for-byte parity. For its slow paths it calls the same scripts
  (`resolve-context.sh`, `task-identity.sh`, `git-invocations.sh`, `tracker.sh`).
- **`hooks/run` is the entry point** an agent's hook registration calls: `hooks/run <agent>
  <subcommand>`, and the skills' `hooks/run state …`, which without the binary does nothing. It finds the binary (`$BATON_HOOK_BIN`, `~/.cargo/bin/baton-hook`, then `PATH`)
  and passes it the plugin's root. **Without the binary it fails open**: the guards allow the call,
  and it says so once per session, pointing at `baton:doctor`. Failing closed would block every
  shell command the moment a plugin update lands ahead of the binary.
- **One version.** The binary and the plugin share a version number (the build refuses a
  mismatch). The binary refuses a plugin of another major, again failing open with one notice per
  session.
- **kiro** fires `SessionStart` only for a new session, and on a resume only `UserPromptSubmit`, so
  for kiro the session-start note is given once per session on whichever comes first. The session's
  launch directory comes from `BATON_SESSION_DIR`.
- **Installing:** `baton:doctor` checks for it and offers the install (`scripts/hook-binary.sh`):
  `cargo install --locked --force --git https://github.com/<you>/maestro --rev <commit> baton-hook`
  (Rust 1.91+), where `<commit>` is the one the plugin was installed from (its `gitCommitSha` in
  Claude Code's `installed_plugins.json`). Without `--rev` cargo builds main, which is ahead of the
  plugin as soon as anything lands, so "reinstall to match" never converged before 0.43.0. With no
  recorded commit (a dev clone, a kiro install) it falls back to main and says so. From 0.44.0
  doctor's fermata reinstall (`scripts/fermata-check.sh`) is pinned to the same commit, the same
  way, through `hook-binary.sh install-cmd fermata`.
- **Drift.** The plugin updates itself on every session start; neither binary does, and a worker
  that merges a change to one never reinstalls it. From 0.60.0 `baton:doctor` (which session-start
  runs) asks `hook-binary.sh drift` whether either is behind the plugin: baton-hook older than the
  plugin's version, or fermata older than the fermata version at the plugin's installed commit
  (read from the marketplace clone at that commit; unknown, and so not compared, when no commit is
  recorded). It prints one line and offers one command that rebuilds every binary that is behind
  at that commit: `cargo install --locked --force --git <repo> --rev <commit> baton-hook fermata`.
- **Update the plugin first.** `claude plugins update baton@maestro`, restart, then `baton:doctor`:
  the binary is built for the plugin you are on, and a baton:doctor older than 0.37.0 knows nothing
  about `baton-hook` at all. The shim's "not installed" notice and doctor both say so.

Since baton 0.37.0 `hooks.json` runs `hooks/run`, so a Claude Code install needs the binary as
much as a kiro one: **install it before updating to 0.37.0**, or the guards are off until you do.
The state directory's writes need a binary from 0.38.0 on; an older one leaves the guards working
and skips them silently, and `baton:doctor` reports the version gap as a warning. `baton:status`
needs one from 0.39.0 on, which derives the workflow state; with an older one its answer is
`unknown`, pointing at `baton:doctor`.
See [docs/kiro-agent-plan.md](../docs/kiro-agent-plan.md) §4.2.

### Config-driven customization (no plugin edits)
Everything tailorable lives in your workspace repo:

- **`startup_tasks`** — what runs every time you start a context (default: align → tool check
  → cleanup review → status; `sweep` is opt-in).
- **Lifecycle `hooks`**, grouped by the session they run in — every action sees the task's
  identity group (`LEAF`, `SLUG`, `BR`, `SESSION_NAME`, `SESSION_TITLE`):
  - `home` (orchestrator session): `on_dispatch`, `on_cleanup`.
  - `worker` (worktree session): `on_resume`, `pre_pr`, `pre_finish` (e.g. tests/lint/build),
    `post_finish`, and — for review tasks — `on_review_notes` (put a review's non-blocking notes
    on the ticket linked to the PR).

  **[`references/hooks.md`](./references/hooks.md)** documents all seven in full — when each fires,
  exactly which variables it gets, what it can and can't change, and diagrams of the whole flow
  with the hook points marked. Start there before writing one.
- **`handoff`** — `launcher`, `args`, and `dangerous`: how a worker session gets opened, and
  what the launcher is handed. Pluggable without touching a skill.
- **`work_mode.home`** — where `<name>-start` opens the orchestrator. `inline` (default) uses
  the shell you typed it in; `tmux-session` gets-or-creates one tmux session per context, so
  starting several contexts doesn't stack their orchestrators into a single window. Reattaching
  deliberately does *not* re-run `baton:session-start` — "take me back to my `jbh` window" and
  "re-align everything" are different requests.
- **`naming`** — the session-name/title formats, and whether slugs are written or mechanical
  (plus `home_session` for the `tmux-session` home mode above).
- **Reply convention**: not configured. Baton tells every home session to head per-task parts of
  its replies with `### <task-id>`, so a reader such as fermata can show each task its own part of
  the conversation, and to pose every question for the user with the tracker's `ask`
  ([`references/orchestrator-replies.md`](./references/orchestrator-replies.md)).
- **Asking questions**: not configured. Every baton session, worker or home, is told to ask in
  plain text as a numbered list ending `Reply with a number, or your own answer.`, never through
  a modal picker such as `AskUserQuestion` (fermata can type an answer but cannot answer a
  dialog). `tracker.sh ask` records the question as a decision and prints that text. A question
  written by hand in the same format is recorded by the turn-end hook, so it reaches fermata too
  ([`references/asking-questions.md`](./references/asking-questions.md)).
- **`guidance.md`** — evolving preferences the skills load and honor on every run.
- **Retrospective** (toggleable) — after configured points, baton asks "what could have gone
  better?" and folds your answer back into `guidance.md`/hooks/preferences. The workflow
  improves per context over time, with no skill changes.

## Requirements

- `git` (worktrees), `gh` (GitHub operations).
- Whatever the context's **task tracker backend** needs — [`bd`](https://github.com/steveyegge/beads)
  for the built-in `beads` one. `baton:doctor` asks the backend rather than assuming; a context
  on a different backend is checked for *its* tools. For beads, **pin it**: set
  `task_tracking.bd_version` to the exact bd every writer of that tracker runs (and `bd_bin` if
  this machine needs a second binary for it, e.g. `bd-iq`). A newer bd migrates a tracker's
  schema on first use and forks it from the other writers, so baton refuses one newer than the
  pin, and doctor installs the pinned release checksum-verified — never `brew install beads`,
  which is always the latest. See [references/tracker.md](./references/tracker.md#beads-which-bd-and-which-version).
- `yq` + `jq` — the config resolver.
- [`baton-hook`](#the-hook-binary), the binary that runs baton's hooks, built with `cargo` (Rust
  1.91+) from the plugin's own commit:
  `cargo install --locked --force --git https://github.com/<owner>/maestro --rev <commit> baton-hook`.
  Without it the hooks fail open, so the guards and the session-start orientation are off;
  `baton:doctor` flags it and offers the install.
- `tmux` — for the default new-session handoff, which uses **plain tmux**: baton opens the
  worker session itself, so there's nothing to configure. Without tmux, use a same-session work
  mode. [`tmuxinator`](https://github.com/tmuxinator/tmuxinator) or any other wrapper is
  **optional** — point `handoff.launcher` at it if you prefer. `work_mode.home: tmux-session`
  needs tmux too, independently of the handoff (it falls back to inline with a warning if tmux
  isn't there).

Optional, never required:

- [`dolt`](https://github.com/dolthub/dolt) — lets the drift check read an *embedded-mode* beads
  tracker's history (`bd sql` does not work in embedded mode). Without it, pushes still happen;
  the session-start drift line just says "unknown" and why.

- [`check-jsonschema`](https://github.com/python-jsonschema/check-jsonschema) — upgrades config
  validation to a full JSON Schema validator. Without it, baton falls back to a built-in jq
  checker covering the subset the schema uses, so validation works either way.

`baton:doctor` checks all of this and offers to fix what's missing — and it re-runs as a
default startup task, so environment drift gets caught over time.

## Getting started

```sh
claude plugins marketplace add <you>/maestro
claude plugins install baton@maestro
```

**Upgrading an existing install?** Update the plugin before anything else
(`claude plugins update baton@maestro`, then restart Claude Code), then run `baton:doctor`. A
baton:doctor older than 0.37.0 knows nothing about `baton-hook`, so it cannot tell you the hooks
are off, and the binary must be built for the plugin version you will actually run.

Then, in Claude Code:

1. **`baton:setup`** — one-time machine bootstrap (shell wiring, tool check).
2. **`baton:configure`** — create your first context: it scaffolds a `<name>-workspace` repo,
   asks for your member repos / GitHub owner / preferences, registers it, and (optionally)
   creates the context's task-tracking repo. Each context you add gains a `<name>-start`
   shell command automatically.
3. **`<name>-start`** (e.g. `personal-start`) — open a home session for that context: it
   aligns everything and shows you what to pick up.
4. **`baton:start`** — begin a task: pick or create a leaf bead, get a worktree + worker
   session. **`baton:finish`** closes it out. **`baton:cleanup-worktrees`** reviews worktrees,
   auto-removing confirmed-ready ones and asking for the rest.

## Skill catalog

| Skill | What it does |
|-------|--------------|
| `baton:setup` | One-time machine bootstrap: shell wiring, loader, tool check. |
| `baton:doctor` | Verify required tools are present; offer to fix. Also a default startup task. |
| `baton:configure` | Create/edit a context (workspace repo + `context.yaml` + guidance). |
| `baton:onboard` | Briefing on how baton works and your registered contexts. |
| `baton:whereami` | Report the auto-detected context and resolved paths. |
| `baton:start [task]` | Start a task: resolve a leaf bead, create a worktree, hand off. `--review <PR>` starts a review of somebody else's PR instead (see [Reviewing PRs](#reviewing-prs)). |
| `baton:resume` | (Worker session) pick up the bead for the current worktree and begin — or, if the branch already landed, route to `baton:finish` instead of restarting the work. |
| `baton:status` | (Worker session) report where this worktree's task stands — criteria, blockers, PR/checks, and one overall state. Strictly read-only. |
| `baton:finish [task]` | Close the leaf, run finish hooks, and optionally run a retrospective. Auto-merges + skips confirmations for `autonomous-safe` leaves. |
| `baton:cleanup-worktrees` | Review finished worktrees; auto-remove confirmed-ready ones, confirm the rest. Scans in a background agent by default (`--inline` to debug the scan). |
| `baton:session-start` | Run the context's startup tasks (invoked by `<name>-start`). |
| `baton:split [parent]` | Decompose a bead into child leaves mid-work. |
| `baton:new-repo <name>` | Propose + create a new repo under the context's owner (with signoff). |
| `baton:task-add` / `baton:task-list` | Quick-capture / list tasks in the active context. `--autonomous-safe` marks a task for end-to-end unattended handling. |
| `baton:remember` | Save a preference into the active context's `guidance.md`. |
| `baton:beads` | Audit the beads backend's own safety rules. The one skill that runs `bd` directly — it *is* the backend's audit; applies only when `task_tracking.type` is `beads`. |

## Adapt it to your own contexts

baton ships **no** assumptions about your repos, orgs, or paths. To use it, you write a
`context.yaml` (via `baton:configure`) describing:

- where your task tracker lives and which backend serves it (`task_tracking`),
- which repos belong to the context (`member_repos`) — the cwd-based auto-detection key,
  alongside the workspace repo itself, which always resolves to its own context,
- your GitHub owner and new-repo naming (`github`),
- which coding agent sessions run in (`agent`, optional: Claude Code when omitted),
- how work starts (`work_mode`, `handoff`), what runs on startup (`startup_tasks`),
- optionally, how tasks are named (`naming`),
- lifecycle `hooks` and `guidance.md`.

No code changes, no fork. That's the whole point.

### Sample config

**[`references/context.example.yaml`](./references/context.example.yaml)** is a fully
annotated `context.yaml` — every field baton reads, with valid values, defaults, and the
optional direnv-on-dispatch pattern. Read it to see the whole surface at a glance, or copy it
into your workspace repo and fill in the `<placeholders>`.

`baton:configure` writes this same schema interactively and is the recommended way to create a
context; the sample is the reference you keep open while editing one by hand.

### Validated, not just documented

**[`references/context.schema.json`](./references/context.schema.json)** is the machine-readable
contract. It matters because every skill reads config as `jq -r '.x // <default>'` — so a typo'd
key never errors, it just silently falls back and your setting quietly doesn't apply:

```yaml
naming:
  sesion_name: "{leaf}"      # no error; you get default names and no clue why
```

`additionalProperties: false` turns that into a message. `baton:doctor` validates your context
on every run, or check one by hand:

```sh
baton/scripts/validate-context.sh [path/to/context.yaml]
```

Point your editor's YAML language server at the schema for live validation while editing — add a
`# yaml-language-server: $schema=<path>` line at the top of your `context.yaml`.

Your own config lives **outside** this plugin — nothing you tailor is ever committed here:

```
~/.config/baton/registry.yaml      # lists your workspace repos ($BATON_REGISTRY overrides)
~/code/<name>-workspace/
├── context.yaml                   # the schema above
└── guidance.md                    # evolving preferences the skills load every run
```

## License

MIT — see [../LICENSE](../LICENSE).
