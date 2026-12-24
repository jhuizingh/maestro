# The baton state directory

baton keeps everything a frontend shows in a directory of plain files: the tasks of each context
as the tracker last showed them, their branches and change requests as the forge last showed
them, the questions waiting on the user, and the live state of every agent session on this
machine. Readers (fermata, a statusline, a menu-bar app, anything) watch the directory and render
it. **They never call the tracker or the forge, and never open an agent's own files.** Anything a
reader does on the user's behalf (answer a decision, ask for a refresh, reopen a session) goes
through baton's frontend command, `scripts/frontend.sh` ([frontend.md](./frontend.md)), never
through `tracker.sh`, `forge.sh` or the backends' own tools.

This file is the contract: where the directory is, what is in it, the shape of every file, how
writers write and how readers read. **The format is the seam**: a reader written against this file
works whatever tracker, forge and agent produced the state.

```
 tracker.sh writes ─────┐                       Claude Code hooks ─┐    baton skills: start ·
 state.sh refresh ──────┤                       kiro hooks ────────┤    resume · pr · finish ·
 (tracker + forge reads)│                                          │    cleanup
                        ▼                                          ▼            ▼
                 baton-state Store                   baton-hook <agent> event   baton-hook state write
                 (tracker parts, summary)            (the agent's payload        (lifecycle facts)
                        │                             decoded here, nowhere else)     │
                        └──────────────────┬───────────────────┴──────────────────────┘
                                           ▼
        ${XDG_STATE_HOME:-~/.local/state}/baton/contexts/<context>/    ← THIS CONTRACT
          context.json               the context: who you are, counts, the active tasks
          tasks/<leaf>.json          each active task: tracker record, questions, branches, local work
          sessions/<session>.json    each session: home (no leaf) or worker (leaf)
          launches/<leaf>.json       each agent launched whose hook hasn't run yet
          events/<leaf>.jsonl        append-only history of a task
          events/_home.jsonl         append-only history of the home sessions
                                             ▼
        readers: fermata, statuslines, anything — watch and render
                                             │
                                             └─ act through frontend.sh (refresh, reply, resume-argv, …)
```

**Status.** Schema 2. The writer is the `baton-state` library (`baton-state/` at the repo root),
used by `baton-hook`: `baton-hook <agent> event` (`claude-code` or `kiro`) for the session hooks,
and `baton-hook state …` for everything else. fermata is a
reader, through the same library. baton's own readers are `baton-hook state sessions` and
`baton-hook state read`, which `agent.sh sessions` and the sweep use. Where this file says "the
writer", it means that library; a writer in any other language has to follow the same rules.

Schema 2 makes baton the owner of the tracker for its readers: the tracker's view of each task,
its questions and its branches are copied in, so a reader needs nothing else. A part no writer has
filled in yet is `null` ("never observed", below).

## What belongs here, and what doesn't

| here | not here |
|---|---|
| each active task's tracker record: title, status, priority, assignee, parent, labels, declared state, text | tasks that are neither active nor worked on here (they are counted, not listed) |
| the task's decisions, open, answered and resolved, with options, recommendation and replies | anything the tracker doesn't hold: a reader never adds its own records |
| the task's branches from the registry, and each change request's observed state and checks | full transcripts: they stay in the agent's own store (an optional pointer is allowed, below) |
| the context's summary: who you are, the counts, the list of active tasks | configuration: that is `context.yaml` |
| which sessions are running here, where (pane, process), and what each is doing | other machines' sessions |
| which agents were launched here and haven't reached their first hook yet | |
| the last prompt, last message, last tool, open question or permission | |
| the derived workflow state and the dated inputs it came from | |
| history of turns, questions, workers and transitions | |

The tracker stays the durable, shared record and the only place a write goes; these files are a
**projection** of it, dated. Every part copied from the tracker or the forge carries the time it
was observed (`observed_at`), so a reader shows how old it is rather than presenting it as now. A
reader with no tracker on its PATH and no network still shows everything here, with its age.

## Where it is

```
${XDG_STATE_HOME:-$HOME/.local/state}/baton/contexts/<context>/
```

- `<context>` is the context's `name` from `context.yaml`. The schema restricts it to
  `^[a-z0-9][a-z0-9-]*$`, so it is used as a directory name as is.
- A reader lists `contexts/` to find every context with state on this machine. A context directory
  with nothing in it means "no state", not an error.
- **Other names under `baton/` are not part of this contract.** `baton/hook/` (the once-per-session
  markers of `baton-hook` and its `hooks/run` shim) already lives there; that is why contexts sit one level down
  rather than directly under `baton/`.
- A writer and a reader must resolve `XDG_STATE_HOME` the same way. A reader started by launchd or
  systemd should be given the user's `XDG_STATE_HOME` if it is set at all.
- Directories are created by the writer on first use, mode `0700`; files are `0600`. Prompts,
  messages and task text can carry anything a user typed.
- Nothing is written for a session that belongs to no context (an agent session outside any baton
  workspace or worktree).

### File names

Ids come from trackers and agents, so they are encoded before they become file names:

- **encode(id)**: every byte outside `A-Z a-z 0-9 . -` is written `%XX` (upper-case hex), and a
  leading `.` is written `%2E`. `_` and `%` are therefore always encoded. `wk-12.3` stays
  `wk-12.3`; `DOT/1234` becomes `DOT%2F1234`.
- **A name starting with `_` is never an encoded id**, so baton reserves those names for itself
  (`events/_home.jsonl`).
- **A name starting with `.` is never a state file.** Writers use dot names for temporary files and
  locks, and readers skip them.
- **The id inside the file is authoritative.** A reader takes `leaf` or `session_id` from the
  content and never decodes a file name to learn it.
- `context.json` sits in the context directory itself, beside the three subdirectories, and is the
  only file there.

## Rules every file follows

### Schema version

Every JSON file, and every line of every `.jsonl` file, carries `"schema": 2` as an integer.

- **Within a version, fields are only ever added.** A field is never removed, renamed or given a
  new meaning, and the value sets of the enumerations below only grow.
- **Readers ignore fields they don't know**, and treat an enumeration value they don't know as
  `unknown` (for `status`, the reader shows it as text and assumes nothing).
- An incompatible change is a new number. A reader that meets a `schema` higher than it supports
  skips that file or line, says so once, and carries on with the rest. A writer never writes two
  versions of one file side by side.
- **An older `schema` is not read.** A file or line from an older version is skipped without a
  report: it is history from before an upgrade. A writer that finds an older snapshot replaces it
  with a new one, and pruning (below) deletes the rest. Nothing migrates one version to the next.
- Every field listed below is always present unless the table says *optional*. "Optional" means
  the key may be missing; a reader treats a missing key and `null` alike.

### Times and text

- Times are RFC 3339 UTC strings with a `Z` and second precision or finer:
  `2026-12-03T18:08:05Z`. A date-only value (`until` on a parked branch) is `YYYY-MM-DD`, as the
  tracker holds it.
- Free text (prompts, messages, question text, task text) is stored as written, capped at
  **16 KiB** of UTF-8 (cut on a character boundary). A capped value is accompanied by
  `"<field>_truncated": true` in the same object. Where the end of a text matters more than its
  start (`last_message`, a task's `notes`), the end is kept. Readers render the text as text: it
  is never markup, a command or an instruction.

### Observed parts

A part copied from the tracker or the forge is an object carrying **`observed_at`**: when baton
read that source. It is the time of the read, not of the source's last change (the tracker's own
`updated_at` is in the record for that).

- **`null` means never observed** on this machine; a reader says "not read yet", not "none".
  An observed empty list (`"items": []`) means the source was read and had nothing.
- A failed read leaves the last good part, and its `observed_at`, as they were. A reader works out
  staleness from `observed_at` alone and never needs to be told a read failed.
- Each part is written whole: a writer replaces the part, never merges into it, so a reader never
  sees half of one read and half of another.

### Writing a snapshot file (`context.json`, `tasks/`, `sessions/`)

1. Take the file's lock: an advisory exclusive `flock` on `.<name>.lock` beside it (created if
   missing, never deleted while the directory exists).
2. Read the current file, if any, and change only the fields this write owns (below). A writer
   that finds a file with a higher `schema` than it supports leaves it alone and reports it.
3. **If nothing a reader shows changed, stop.** A file is rewritten only when a value changes, so a
   watcher wakes only for real changes. The stamps (`updated_at`, `last_activity` and every
   `observed_at`) are coalesced: a write whose only change is to them happens at most once a
   minute.
4. Write the whole new document to `.<name>.tmp.<pid>.<random>` in the same directory, then
   `rename` it over `<name>`. A watcher never sees a half-written file.
5. Release the lock.

Readers never lock. A reader that gets a parse error on a snapshot file has raced nothing (renames
are atomic); the file is bad, and the reader reports it and keeps its last good copy.

### Appending to an event log (`events/`)

- One event is one line: a complete JSON object followed by `\n`, written with a single `write`
  on a file opened with `O_APPEND`, while holding the log's lock (`.<name>.lock`). Two writers
  therefore never interleave.
- Lines are never edited or removed; the whole log is removed with its task (below).
- A reader remembers how far it has read and reads only new lines. A final line without a
  trailing `\n` is not finished: the reader leaves it and reads it again next time. A line that
  doesn't parse is skipped and reported.
- **Write order.** A hook appends its event lines *before* it rewrites the snapshots they
  explain. A reader woken by a snapshot change (a dialog closed, a question opened) therefore
  finds the `answer` or `question` lines behind it already in the log.
- A reader that acts on lines once should key what it has read by the file's identity (device
  and inode), not its path: rotation renames `_home.jsonl` to `_home.1.jsonl` without changing
  the file, and a read offset kept by identity carries across the rename.

### Who owns which fields

Each field of a snapshot has **one owner**, and a write changes only the fields it owns, under the
lock, so the writers never undo each other. A reader cannot tell (and doesn't need to know) which
one wrote a field. The owners:

| owner | writes | through |
|---|---|---|
| **tracker** | the parts copied from the tracker and the forge, and `context.json` | whatever read or wrote the tracker or the forge: `baton-hook state observe` (from `tracker.sh`, after every write verb), `state.sh refresh`, `baton-hook state write --tracker` (from `baton:start` and `baton:resume`), and the `baton-state` library's `Store` for any other baton writer |
| **hook** | what a session is doing | `baton-hook <agent> event` |
| **skill** | the lifecycle facts baton's skills observed | `baton-hook state write` |
| **launch** | the launch records (`launches/`), until the agent's hook takes one over | `baton-hook launch`, run by `baton:start` before its launcher and by the launch step; the hook removes it |
| **derive** | the workflow state | the workflow derivation, from either of the last two |

## `context.json`

The context as a whole: who you are on its tracker, how many tasks it has, and which of them are
active (and so have a task file). Written by the tracker owner.

```json
{
  "schema": 2,
  "context": "work",
  "whoami": {"user": "Sam Lee", "source": "git user.name", "observed_at": "2026-12-03T20:15:40Z"},
  "tasks": {
    "active": ["wk-12.3", "wk-14", "wk-19.1"],
    "counts": {"active": 3, "backlog": 11, "hidden": 1, "state_unknown": 1},
    "observed_at": "2026-12-03T20:15:40Z"
  },
  "updated_at": "2026-12-03T20:15:40Z"
}
```

| field | type | meaning |
|---|---|---|
| `schema` | `2` | |
| `context` | string | the context name, equal to the directory's |
| `whoami` | object \| null | observed `tracker.sh whoami`: `user` (the name `claim` assigns tasks to, compared with a task's `assignee` to tell "mine"), `source` (where the tracker got it), `observed_at`. `user` and `source` are null when the tracker was asked and could not say; a reader then shows everyone's tasks and says why |
| `tasks` | object \| null | the observed task list: `active`, `counts`, `observed_at` |
| `tasks.active` | list of strings | the leaf ids of the active tasks, in the tracker's order, then any task active only by its local work. Each has a `tasks/<leaf>.json` |
| `tasks.counts` | object | `active`, `backlog`, `hidden`, `state_unknown`, each an integer, defined below |
| `updated_at` | time | |

**Active** is the set a frontend lists as rows. A task is active when it is not closed and any of:
its status is `in_progress`; it has a declared state (`declared-state.md`); it carries
`needs-decision`; or it has local work on this machine (a task file with a `worktree`).

| count | is |
|---|---|
| `active` | the length of `active` |
| `backlog` | the tracker's other non-closed tasks: open, not active. They have no task file |
| `hidden` | active tasks assigned to someone other than `whoami.user`: what a reader showing only "mine" leaves out. `0` while `whoami.user` is unknown |
| `state_unknown` | active tasks nothing places: no declared state, no live session, no open change request on any branch, and not parked (no branch with `keep_task_open: "yes"`, no `ready-for-worktree-delete` label) |

The counts are baton's, so every reader agrees on them. A reader that offers other views (a single
assignee, a label filter) computes those from the task files.

## `tasks/<leaf>.json`

The file a reader mostly wants. There is one for every active task (above), and for every task
with local work here, whichever writer gets to it first.

```json
{
  "schema": 2,
  "leaf": "wk-12.3",
  "context": "work",
  "kind": "task",
  "agent": "claude-code",
  "repo": "widgets",
  "branch": "wk-12.3-export-csv",
  "worktree": "/home/sam/code/widgets-worktrees/wk-12.3-export-csv",
  "tracker": {
    "title": "Export the report as CSV",
    "description": "…", "acceptance_criteria": "…", "notes": "…",
    "status": "in_progress", "priority": 2, "type": "task",
    "assignee": "Sam Lee", "parent": "wk-12",
    "external_ref": null,
    "ancestors": [{"id": "wk-12", "title": "Exports", "type": "epic", "status": "open",
                   "external_ref": "jira-ABC-100"}],
    "remote": {"ref": "jira-ABC-100", "from": "wk-12"},
    "labels": ["needs-decision", "repo-widgets"],
    "state": {"state": "waiting-on-me", "on": null, "until": null, "why": "Which delimiter?",
              "next": null, "by": "Sam Lee", "at": "2026-12-03T20:10:00Z"},
    "created_at": "2026-12-01T09:00:00Z", "updated_at": "2026-12-03T20:10:00Z",
    "closed_at": null, "close_reason": null,
    "observed_at": "2026-12-03T20:15:40Z"
  },
  "decisions": {
    "items": [{
      "id": "d4f2a91", "question": "Which delimiter?", "options": ["comma", "semicolon"],
      "recommendation": "1", "asked_at": "2026-12-03T20:10:00Z", "asked_by": "session",
      "status": "open", "answer": null, "answered_at": null, "pending_question": null,
      "replies": [], "resolved_at": null, "resolved_by": null, "outcome": null,
      "updated_at": "2026-12-03T20:10:00Z"
    }],
    "observed_at": "2026-12-03T20:15:40Z"
  },
  "branches": {
    "items": [{
      "repo": "widgets", "branch": "wk-12.3-export-csv",
      "worktree": "/home/sam/code/widgets-worktrees/wk-12.3-export-csv",
      "status": "pr-open", "pr": "91", "created": "2026-12-01T09:05:00Z",
      "updated": "2026-12-03T19:00:00Z",
      "change": {
        "forge": "github", "repo": "acme/widgets", "number": 91,
        "url": "https://github.com/acme/widgets/pull/91",
        "state": "open", "draft": false, "merged_at": null, "mergeable": "yes",
        "checks": {"state": "failing", "failing": ["test"], "pending": [],
                   "runs": [{"name": "test", "state": "failing", "url": "https://ci.example/run/7"}]},
        "review_decision": "review_required", "review_requests": ["pat"],
        "observed_at": "2026-12-03T20:15:42Z"
      }
    }],
    "observed_at": "2026-12-03T20:15:40Z"
  },
  "review": null,
  "last_prompt": "run baton:resume",
  "last_message": "The export works; opening the PR next.",
  "last_tool": "Bash",
  "last_activity": {"at": "2026-12-03T20:16:02Z", "what": "tool: Bash", "source": "hook:claude-code"},
  "workflow": null,
  "created_at": "2026-12-01T09:05:00Z",
  "updated_at": "2026-12-03T20:16:02Z"
}
```

| field | type | owner | meaning |
|---|---|---|---|
| `schema` | `2` | | |
| `leaf` | string | | the tracker id of the task. Authoritative over the file name |
| `context` | string | | the context name, equal to the directory's |
| `kind` | `task` \| `review` | skill | `review` for a review of somebody else's PR (`pr-review`), as `TASK_KIND` in the identity carrier |
| `agent` | string \| null | skill | the `agent.type` that owns the worktree (`claude-code`, `kiro`); null with no local work |
| `repo` | string \| null | skill | the member repo's name, as in `context.yaml`, of the local worktree |
| `branch` | string \| null | skill | the local worktree's branch |
| `worktree` | string \| null | skill | absolute path of the local worktree. Set means the task has local work here |
| `tracker` | object \| null | tracker | the task as the tracker holds it, below |
| `decisions` | object \| null | tracker | its decisions: `items`, `observed_at`, below |
| `branches` | object \| null | tracker | its branches from the registry, each with its change request: `items`, `observed_at`, below |
| `review` | object \| null | tracker | for a `pr-review` task, whether the review is waiting on you: `pending`, `why`, `observed_at`, below. Null for any other task, and until observed |
| `last_prompt` | string \| null | hook | the last prompt a person (or a reader on their behalf) gave a session on this task |
| `last_message` | string \| null | hook | the end of the last turn's final message |
| `last_tool` | string \| null | hook | the agent's name for the last tool called |
| `last_activity` | object | hook, skill | the newest local activity of any kind: `at`, `what` (short text), `source` (as in events). A file the tracker owner created before any local activity carries `what: "created"` and an empty `source`: no activity yet, and `at` is only when the file was made |
| `workflow` | object \| null | derive | phase, ball, flags and their dated inputs; null until the derivation writes it. Every `state refresh` writes it for each task it writes. Below |
| `created_at`, `updated_at` | time | | when this file was created, and last rewritten |

**Sessions are not listed in the task file.** A session file names its `leaf`, and that is the
only copy of the link; a reader finds a task's sessions by that field.

### `tracker`

The task object `tracker.sh get` returns (`tracker.md`, "Task object"), without `id` (that is
`leaf`), plus `observed_at`. The same names and values, so nothing is translated twice:

| field | type | meaning |
|---|---|---|
| `title` | string | |
| `description`, `acceptance_criteria` | string | capped, keeping the start |
| `notes` | string | the long-form notes, capped keeping the **end** (the newest notes) |
| `status` | string | `open` \| `in_progress` \| `blocked` \| `closed` \| `unknown` |
| `priority` | integer \| null | 0 is highest |
| `type` | string \| null | the tracker's type (`task`, `bug`, `epic`, …) |
| `assignee` | string \| null | null when unassigned |
| `parent` | string \| null | the parent task (an epic) |
| `external_ref` | string \| null | the task's id in an outside tracker that is the official record (`tracker.md`, "Task object") |
| `ancestors` | list of objects | the local tree above the task, **nearest first**: `[0]` is the parent, `[1]` the grandparent, to any depth. Each is `id`, `title`, `type`, `status`, `external_ref`, as the tracker last showed that task. `[]` for a top-level task. Walked by the writer at each refresh, not by a backend: from the refresh's own task list, plus one `get-many` per generation for the tasks above that the list lacks (a closed epic). A task that cannot be read ends the walk as an entry with only its `id` (the rest null). A tracker write between refreshes (a skill's `state write --tracker`) keeps the walk while `parent` is unchanged, and empties it when `parent` changed, until the next refresh |
| `ancestors_truncated` | `true` \| absent | the walk stopped at a repeated id (a loop) or at depth 16, so `ancestors` is not the whole chain |
| `remote` | object \| null | the outside ref the task goes by: `ref`, its own `external_ref`, else the nearest ancestor's; `from`, null when the task carries it itself, else the ancestor it is inherited from. So local tasks split under one that mirrors an outside ticket show that ticket, without the outside tracker knowing of them. The outside tracker's own hierarchy (epic, story, …) is not baton's: a frontend gets it from its own adapter, keyed by `ref` |
| `labels` | list of strings | every label, as the tracker holds them |
| `state` | object \| null | the declared state (`declared-state.md`): `state`, `on`, `until`, `why`, `next`, `by`, `at`; null when none is declared |
| `created_at`, `updated_at`, `closed_at` | time \| null | the tracker's own times |
| `close_reason` | string \| null | |
| `observed_at` | time | when `get` (or the `list` that carried it) was read |

### `decisions`

`items` is what `tracker.sh decisions <leaf> --all` returns: every decision object
(`tracker.md`, "Decision object"), oldest first, resolved ones included, with the same fields:
`id`, `question`, `options`, `recommendation`, `asked_at`, `asked_by`, `status` (`open` \|
`answered` \| `resolved`), `answer` (`{text, at, by}` \| null), `answered_at`,
`pending_question` (`{text, at, by}` \| null), `replies` (`[{kind, text, at, by, via}]`),
`resolved_at`, `resolved_by`, `outcome`, `updated_at`. `question` and each reply's `text` are
capped. `asked_by` is free text naming who posed it; baton itself uses `session`, `orchestrator` and
`turn-end` (a question the turn-end hook recorded because the session had not). A task with no
decisions has `"items": []` once read.

The task is waiting on the user while any item is `open`. A reader that answers one sends the
answer through baton; it reaches this file when baton next writes the part, never by the reader
editing it.

### `branches`

`items` is what `tracker.sh list-branches <leaf>` returns: every branch entry (`tracker.md`,
"Branch entry"), oldest first, with the same fields: `repo` (null when the registry never
recorded one; see "Refresh"), `branch`, `worktree`, `status`
(`open` \| `pr-open` \| `merged` \| `no-change` \| `abandoned` \| `reviewed`), `created`,
`updated`, and the optional `kind`, `pr`, `pr_url`, `ready`, `keep_task_open`, `waiting_on`,
`until`, `no_pr_needed`, `review_state`, `previous_branches`, `revisions`. Registry values are
strings, as the registry holds them (`"pr": "91"`).

**Why a task is parked** is here: an entry with `keep_task_open: "yes"` carries `waiting_on` (what
has to happen) and `until` (the `YYYY-MM-DD` to look again by).

Each item adds one field, **`change`** (object \| null): the change request on that branch as the
forge last showed it, from `forge.sh change-get --with checks,reviews` (`forge.md`, "Change
object"), with the same names and lowercase values, plus its own `observed_at` (the forge is read
separately from the tracker):

| field | type | meaning |
|---|---|---|
| `forge`, `repo`, `number`, `url` | | its identity |
| `state` | string | `open` \| `merged` \| `closed` |
| `draft` | boolean | |
| `merged_at` | time \| null | |
| `mergeable` | string | `yes` \| `no` \| `unknown` |
| `checks` | object \| null | `state` (`passing` \| `failing` \| `pending` \| `none`), `failing` and `pending` (check names), and `runs`: `[{name, state, url}]`, one per check, its latest run, oldest first (`forge.md`, `checks.runs`; `state` is `passing` \| `failing` \| `pending`, `url` its page or null). Null when checks were not read |
| `review_decision` | string \| null | `approved` \| `changes_requested` \| `review_required` \| `none`; null when reviews were not read |
| `review_requests` | list of strings | logins (or teams) whose review is requested |
| `observed_at` | time | when the forge was read |

`change` is null when the branch has no change request, or the forge has not been read for it.

### `review`

`{pending, why, state, pushed_since, author, observed_at}` on a task labelled `pr-review`; null on every other task and until
the first refresh reads it. It is the verdict of `scripts/pr-review.sh rank`, the one place the
"review waiting on you" rule lives, so a reader never re-derives it:

| field | type | meaning |
|---|---|---|
| `pending` | string | `yes` (waiting on you), `no`, or `unknown` (the PR could not be read) |
| `why` | string \| null | the reason, e.g. `review requested`, `no review submitted yet`, `pushed since your review (CHANGES_REQUESTED)`, `PR merged`, `leaf closed` |
| `state` | string, *optional* | our latest submitted review, upper case (`CHANGES_REQUESTED`, `APPROVED`, …), or `NONE`; `unknown` when who you are could not be read. Absent when the PR was not read |
| `pushed_since` | string, *optional* | `yes` when the PR's head is no longer the commit our latest review was made on, `no`, or `unknown` |
| `author` | string, *optional* | the PR's author |
| `observed_at` | time | when the verdict was computed |

It is written whole by a refresh; a refresh that could not rank (`--no-forge`, or `rank` failed)
leaves the part as it was. Added within schema 2 (additive: a reader of an older file sees it
absent), as is `checks.runs`.

### `workflow`

The workflow state model ([`workflow-state.md`](./workflow-state.md)) defines the contents: its
derivation's `phase`, `ball`, `who`, `until` and `flags`, with the inputs it was given. This
contract fixes the envelope:

```json
"workflow": {
  "phase": "in-review", "ball": "reviewer", "who": ["pat"], "until": null,
  "flags": ["ci-failing"],
  "inputs": {"tracker": {…}, "change": {…}, "git": {…}, "sessions": [{…}]},
  "observed_at": {"tracker": "…", "change": "…", "git": "…", "sessions": "…"},
  "derived_at": "2026-12-03T20:16:02Z"
}
```

- `phase`, `ball` and each of `flags` are strings from the model's closed sets; `who` is a list of
  strings (empty for none), `until` a time or null.
- `inputs` holds what the derivation was given, one object per source, and `observed_at` when
  each source was last read. A reader shows the age of what it shows from `observed_at`.
- `inputs.change` holds the observed state of the change request, with the field names and
  lowercase values of the forge seam's change object (`references/forge.md`).

## `sessions/<session>.json`

One file per agent session baton knows about: a worker session on a task, or a home session. It is
what joins a pane to a task, and lets a reader type into the right place.

```json
{
  "schema": 2,
  "session_id": "9a1c…",
  "agent": "claude-code",
  "role": "worker",
  "leaf": "wk-12.3",
  "context": "work",
  "pid": 41234,
  "launch_dir": "/home/sam/code/widgets-worktrees/wk-12.3-export-csv",
  "cwd": "/home/sam/code/widgets-worktrees/wk-12.3-export-csv",
  "branch": "wk-12.3-export-csv",
  "tmux": {"session": "wk-12.3", "window": "0", "pane": "0", "pane_id": "%17"},
  "status": "needs_input",
  "waiting": {"kind": "question", "text": "Which delimiter?", "since": "2026-12-03T20:10:00Z"},
  "last_prompt": "run baton:resume",
  "last_message": "Which delimiter do you want?",
  "last_tool": "Bash",
  "tool_calls": 57,
  "transcript": {"format": "claude-code-jsonl", "path": "/home/sam/.claude/projects/…/9a1c….jsonl"},
  "started_at": "2026-12-03T18:10:04Z",
  "idle_since": null,
  "ended_at": null,
  "turn_started_at": "2026-12-03T20:02:11Z",
  "declared_state": null,
  "updated_at": "2026-12-03T20:10:00Z"
}
```

All fields are owned by the hooks.

| field | type | meaning |
|---|---|---|
| `schema` | `2` | |
| `session_id` | string | the agent's own session id (Claude's UUID, kiro's `sess_…`). Authoritative over the file name |
| `agent` | string | the `agent.type` that produced it |
| `role` | `home` \| `worker` | `home` runs in the context's workspace; `worker` runs on a task |
| `leaf` | string \| null | the task a worker is on (null for home). Set from the worktree's identity carrier, never guessed |
| `context` | string | |
| `pid` | integer \| null | the agent's process id, for liveness |
| `launch_dir` | string | where the session was launched (`BATON_SESSION_DIR`, else the agent's project dir) |
| `cwd` | string | the session's directory as of its last event |
| `branch` | string \| null | the checked-out branch at `cwd`, as of session start |
| `tmux` | object \| null | where it runs: `session`, `window`, `pane`, `pane_id` (`%N`, stable for the pane's life). Null outside tmux. May be out of date: a reader that types into the pane re-resolves `pane_id` first |
| `status` | string | below |
| `waiting` | object \| null | what it is waiting on, while `status` is `needs_input` or `needs_permission`: `kind` (`question` \| `permission` \| `dialog`), `text`, `since`, and *optional* `decision` (the tracker decision id the question was posed as), `options` (list of strings), `tool` (the tool asking) |
| `last_prompt`, `last_message`, `last_tool` | string \| null | as in the task file, for this session |
| `tool_calls` | integer | tool calls so far |
| `transcript` | object \| null | *optional enrichment*: `{format, path}` of the agent's own transcript. A reader that understands `format` may follow it; nothing needs it to render the state |
| `started_at`, `updated_at` | time | |
| `idle_since` | time \| null | when it last went `idle` |
| `ended_at` | time \| null | set with `status: ended` |
| `turn_started_at` | time \| null | *optional*: when the running (or last) turn began, at its prompt |
| `declared_state` | string \| null | *optional*, a worker's, set at each turn end: `current` when its task's declared state was written during that turn or baton is recording the question the turn ended with, `stale` when it is older than the turn, `none` when the task has none ([declared-state.md](./declared-state.md), "The turn-end marker"). Null while a turn runs, for a home session, and before the first turn end |

### Session status

| `status` | means | set from |
|---|---|---|
| `idle` | at its input line, nothing asked | session start, end of a turn |
| `working` | a turn is running | a prompt submitted, a tool call |
| `needs_input` | stopped on a question to the person | a dialog tool, or the agent's "waiting for input" notification |
| `needs_permission` | stopped on a permission prompt | the agent's permission event |
| `ended` | the session ended normally | the agent's session-end event |

There is **no written `dead`**: nothing is left running to write it when an agent crashes or its
pane is killed. A reader derives it: a session whose `pid` is set and no longer alive (and whose
`status` isn't `ended`) is dead. `pid` is only meaningful on this machine, which is the only place
the directory is read.

A session whose `tmux.pane_id` is reused by a new session is **replaced**: the writer sets the
older file's `status` to `ended` (with `ended_at`) when the new one starts in the same pane or
process.

## `launches/<leaf>.json`

A **provisional session record**: an agent baton launched whose own hook hasn't run yet. Only the
agent's session-start hook writes a session file, so without this an agent that never gets that
far (waiting at a folder-trust prompt, crashed on launch, its binary missing) has a pane and no
record joining it to its task, and a reader can't tell the task's session from no session at all.

Two writers fill in one record, in either order, any number of times:

- **`baton:start`**, just before it runs its launcher or plain tmux (`hooks/run launch
  --record-only`, the launch object's `record`; `references/agent.md`). It knows the context,
  task, agent and worktree, but not the pane or the process, so it writes no seat. This is the
  record a worker gets even when a `handoff.launcher` runs the agent without `{agent_prefix}`.
- **baton's launch step**, in the pane, just before it `exec`s the agent (`references/agent.md`,
  "`--dir`"). It adds the seat: the pane, and a `pid` that is the agent's.

The agent's session-start hook takes it over: it writes the real `sessions/<session_id>.json`,
then removes the launch record, so afterwards there is exactly one file for that launch.

```json
{
  "schema": 2,
  "context": "work",
  "role": "worker",
  "leaf": "wk-12.3",
  "agent": "claude-code",
  "launch_dir": "/home/sam/code/widgets-worktrees/wk-12.3-export-csv",
  "tmux": {"session": "wk-12.3", "window": "0", "pane": "0", "pane_id": "%17"},
  "pid": 41234,
  "launched_at": "2026-12-03T18:10:01Z",
  "status": "launching",
  "updated_at": "2026-12-03T18:10:01Z"
}
```

| field | type | meaning |
|---|---|---|
| `schema` | `2` | |
| `context` | string | |
| `role` | `home` \| `worker` | as in a session file, worked out from the launch directory the same way |
| `leaf` | string \| null | the task a worker is launched for (null for home), from the identity carrier |
| `agent` | string | the `agent.type` launched |
| `launch_dir` | string | the directory it was launched in (`BATON_SESSION_DIR`) |
| `tmux` | object \| null | the pane it was launched in, as in a session file. Null outside tmux, and until the launch step has run |
| `pid` | integer \| null | the launched process, which becomes the agent. Null until the launch step has run |
| `launched_at`, `updated_at` | time | `launched_at` is the first write of this launch; `updated_at` the latest |
| `status` | `launching` | always: a record that is no longer launching is gone |

**It has no `session_id`**, since the agent hasn't made one yet, and it lives in its own directory,
so a reader that only knows `sessions/` never sees it. A worker's file is `encode(leaf)`: one per
task. A home session's is `_home_` then its seat: `encode(pane_id)`, or `pid<N>` outside tmux (a
home launch is only recorded from its pane). Names are not parsed; the content is authoritative.
baton 0.56 named a worker's file `<leaf>_<seat>.json`; the next write for that task absorbs it.

**A write is an upsert.** Each one merges into the task's record: what it knows (seat, pid,
agent, launch directory) overwrites, and what it lacks is kept. So `baton:start`'s seatless write
and the launch step's seated one end as one record whichever comes first, and the same write twice
is the same record. `launched_at` is kept, except on a **relaunch**: a write whose seat differs
from the recorded one (another pane, or another pid). Filling a seat into a seatless record is not
a relaunch.

**One per seat.** A launch in a pane also removes any other record in that pane, in every context,
as a new session replaces an old one in the same pane. A seatless write removes nothing. All
launch-record writes in a context take one lock, `launches/.launches.lock`, and each record is
written whole, by rename.

**Take-over.** At session start (for kiro, the prompt that opens the session) the hook, after
writing its session file, removes the records in its seat: the same `pane_id`, else, outside tmux,
the same `pid`, in every context. If none is in its seat, it removes the record for its own task
(or home) launched in its own launch directory.

**What a reader makes of it** is worked out when reading; nothing writes a failure later:

| state | when | show |
|---|---|---|
| `starting` | under 90 s since `launched_at`, `pid` alive | starting… |
| `not-started` | older, `pid` alive | the agent didn't start (a trust prompt? a hang?), with the pane to open |
| `failed` | `pid` set and not alive, or the pane is gone | the launch failed |

A **seatless** record (only `baton:start` wrote it: the launcher ran the agent without
`{agent_prefix}`) can be `starting` or `not-started`, never `failed`: with no pid or pane there is
nothing to see die. A launcher that puts `{agent_prefix}` in front of the agent upgrades it to a
seated record, and the reader can then say the launch failed.

A live session for the task (or in the same pane) wins over a launch record. A reader **never types
into a pane whose record is launching**: an agent at a trust prompt takes the keys, and Enter
picks its default, "No, exit". Input meant for such a task is not sent to another session without
the user saying so. `baton_state::Launch::state` is the derivation, for Rust readers.

Added within schema 2: a reader that predates it doesn't list `launches/` and is unaffected.

## `events/<leaf>.jsonl` and `events/_home.jsonl`

What a reader shows as history: turns, questions, workers, lifecycle steps and workflow
transitions. A task's events go to `events/<leaf>.jsonl`; home sessions' events (no leaf) go to
`events/_home.jsonl`. With these a reader's conversation and recap views need no transcript.

Every line has this envelope:

| field | type | meaning |
|---|---|---|
| `schema` | `2` | |
| `kind` | string | below. A reader skips a kind it doesn't know |
| `at` | time | when baton recorded it |
| `source` | string | who wrote it: `hook:<agent>` (`hook:claude-code`), `skill:<name>` (`skill:pr`), `tracker` (a write through `tracker.sh`), or `refresh` |
| `session_id` | string \| null | the session it came from, if any |
| `leaf` | string \| null | the task (null in `_home.jsonl`) |

and the kind's own fields:

| `kind` | fields | written when |
|---|---|---|
| `session-start` | `role`, `agent`, *optional* `resumed` (bool) | a session starts or is resumed |
| `session-end` | `reason` (string \| null) | a session ends, or is replaced in its pane |
| `prompt` | `text`, `from` (`person` \| `reader` \| `agent` \| `unknown`) | a prompt is submitted. `reader` is a reader typing on the person's behalf (fermata); `agent` is a prompt the agent queued itself; `unknown` when the hook can't tell |
| `turn-end` | `message` (the end of the final message), *optional* `tool_calls` (in this turn) | a turn finishes |
| `question` | `text`, `options` (list), *optional* `decision`, `tool` | the person is asked something: a decision is recorded with `tracker.sh decide` or `ask` (`source: tracker`, `decision` set, `session_id` null), or a session opens a dialog. One line per decision |
| `answer` | `text`, *optional* `decision`, `from` (`person` \| `reader`) | the question is answered: `tracker.sh reply --kind answer` on the decision (`reader` when it came `--via` a frontend), or the dialog in the session |
| `permission` | `text`, *optional* `tool`, `resource` | the session asks for a permission |
| `worker-start` | `worker_id`, `description`, *optional* `agent_type` | a background or sub-agent is started |
| `worker-stop` | `worker_id`, *optional* `report` (its final text) | it finishes |
| `lifecycle` | `step` (`start` \| `resume` \| `pr` \| `finish` \| `cleanup` \| …), `detail` (string) | a baton skill acts on the task |
| `transition` | `from`, `to` (each `{phase, ball, who?, flags?}`), `cause`, *optional* `occurred_at` | the derived workflow state changes (`docs/workflow-state-model.md`, "Transitions are tracked") |

**Raw hook events are not logged.** A tool call or a status flip changes the session snapshot;
only the kinds above become lines. That keeps a busy day's log for one task in the tens of
kilobytes.

`_home.jsonl` is the one log with no task to be removed with. The writer caps it: when it passes
**1 MiB**, the next append renames it to `_home.1.jsonl` (replacing any older one) and starts a new
`_home.jsonl`. A reader that wants more history reads `_home.1.jsonl` first.

## Removal

- **A task's files go when its worktree goes.** `baton:cleanup-worktrees`, after removing the
  worktree, deletes in this order: the task's session files and launch records, `events/<leaf>.jsonl`, then
  `tasks/<leaf>.json`. Its locks (`.<name>.lock`) go with them. If the task is still active (left
  open on purpose, say), the next write of its tracker parts makes a new task file for it, with no local work.
- **A task that stops being active** (closed, or no longer meeting the rule above) and has no local
  work here has its task file and event log deleted by the tracker owner, when `context.json`'s
  `tasks.active` list is rewritten without it.
- **A reader treats a vanished task file as "no longer active"**, never as an error.
- **Home session files** are pruned by the writer at each home session start: an `ended` or dead
  home session older than **7 days** is deleted.
- **Worker session files** whose task file is already gone (a crash between deletes) are deleted
  by the same pruning.
- **Launch records** whose process is gone (or was never known) and that are over **24 hours**
  old are deleted by the same pruning.
- **Files from an older schema** are deleted by the same pruning.
- Nothing else deletes from the directory. Removing a whole `contexts/<context>/` by hand is safe:
  it means "nothing known", and writers recreate it on their next write.

## Reading it

A reader:

1. Lists `contexts/*/` and, in each, reads `context.json`, then `tasks/`, `sessions/`,
   `launches/` and `events/`, skipping names that start with `.`.
2. Parses each snapshot, skipping (and reporting once) a file with a newer `schema` or one that
   doesn't parse, and skipping silently one with an older `schema`.
3. Joins sessions to tasks by `leaf`. Everything it shows about a task is in its task file: there
   is nothing else to join to.
4. Derives `dead` from `pid` as above, and shows the age of every observed part from its
   `observed_at`.
5. Watches the directories (FSEvents, inotify, or polling) and re-reads a file when a rename lands
   on it. Event logs are read from the last offset.

A reader writes nothing here. Anything it does on the person's behalf (typing into a pane,
answering a decision) is recorded by the hooks and baton writers that see it happen, so the
directory stays a record of what happened rather than of what a reader intended.

## How baton writes it

Not part of the contract (a reader needs none of this), but where each value comes from.

**The tracker owner.** baton is the only thing that reads or writes the tracker and the forge, so
it keeps these files in step from both directions: a write made through baton is written through,
and a refresh brings in everything else.

**Write-through.** Every `tracker.sh` write verb (`create`, `update`, `claim`, `close`,
`reopen`, `label-add`, `label-remove`, `link`, `note`, `state`, `record-branch`, `update-branch`,
`rename-branch`, `decide`, `reply`, `resolve`) writes through: once the verb has succeeded,
`tracker.sh` reads the task back and runs `hooks/run state observe` with its `get` as the
`tracker` part, plus `decisions --all` after a decision verb and `list-branches` after a registry
verb (one `get-many` read where the backend has it). It is in the dispatcher, so every backend and every caller (a skill, a relay replay, an
answer sent through baton) gets it. `observe` creates the task file only when the tracker shows
the task active, and otherwise updates a file that already exists; it keeps each branch's
`change` (the forge is not read on a tracker write) and touches neither `last_activity` nor the
event log. A failed read-back or state write is one line on stderr; the verb's output and exit
status are its own. With no resolved context, or `BATON_STATE_WRITE_THROUGH=off` (for tests), it
is skipped. Without the `baton-hook` binary it is skipped silently, like every state write.

**Lifecycle.** `baton:start` and `baton:resume` also write the `tracker` part from the `get`
they already did (`state write --tracker`). The library builds every part from the seams' own
output: `TrackerTask::from_get` (`get`, `list`), `Decision::observe` (`decisions --all`),
`BranchEntry::observe` (`list-branches`) with `ObservedChange::from_change` (`forge.sh
change-get`) for each change request, and `Whoami::from_whoami`; `Store::update_summary` writes
`context.json`, and `Store::drop_inactive` deletes the task files that stopped being active.

**Refresh.** `scripts/state.sh refresh` is the tracker owner's rebuild, and how writes made on
other machines and by other tools reach this machine's files. (Its tracker reads go through
`tracker.sh`'s read cache: another machine's writes arrive with the pull that invalidates it, and a
write made around the seam shows within the cache's freshness bound, 60 s by default; see
"Keeping the store fast" in [tracker.md](./tracker.md).) It reads through the seams only
(`tracker.sh list --status active`, `whoami`, then one `get-many --with decisions,branches` for
every task to refresh, giving each its `get`, `decisions --all` and `list-branches` in a single
tracker read — on beads one bd process for the whole context rather than up to six per task, each
holding the tracker's lock (jbh-3pif) — and the tasks above them with one `get-many` per
generation; then `forge.sh change-get --with checks,reviews` for every
branch with a change request, each change's `checks.runs` kept, and `pr-review.sh rank` over the tasks labelled
`pr-review`, whose verdict becomes the task's `review` part; `--no-forge` skips both) and writes through `baton-hook state refresh`, which owns the
active rule, the counts and the format:

```
state.sh [--context <file|->] refresh [--context <name>] [--task <id>] [--if-older <seconds>]
                                      [--background] [--no-forge]
```

1. `baton-hook state refresh --plan` turns the task list into the tasks to read in full: the
   ones active by the tracker, and every task with local work here.
2. Each is read; a read that fails is sent as `null`, and the part keeps what it had. A forge
   that says "no change request" (exit 3) clears that branch's `change`; any other forge failure
   leaves it.
3. `baton-hook state refresh` writes each task file, rewrites `context.json` (`whoami`, the
   active list, the counts) and deletes the task files that stopped being active and have no
   local work. With `--task`, only that task's file is written, and `context.json` is left alone.

**One bad task never stops the rest.** A part that doesn't parse (a list entry, or one task's
`get`, `decisions`, `branches`, `review` or `changes`) is skipped, so that part keeps what the
file had; it is reported on stderr with the task id, and the result lists it in `problems`
(`[{"leaf", "part", "error"}]`, empty when there were none), and everything else is written. A
branch entry with no `repo` is not bad: it takes the repo of the task's other entries for the same
branch when they name exactly one, and is otherwise kept with `repo: null`.

A task list that cannot be read stops it before anything is written. A full refresh is
single-flight per context (the `.refresh.running` lock directory); `--if-older` makes it a no-op
while `tasks.observed_at` (with `--task`, the task's `tracker.observed_at`) is younger than that;
`--background` detaches it, with its output in `.refresh.log`. Without the `baton-hook` binary it
reads nothing. It runs:

| when | how |
|---|---|
| after a tracker pull | `tracker-sync.sh pull`, on success, in the background |
| on each sweep | the `sweep` startup task, before `sweep-check.sh` (and in its scheduled prompt), with `--if-older 300`: a tick right after another refresh reads nothing |
| when a session's files are stale | `baton-hook <agent> event`, on session start, a prompt or a turn end, when `tasks.observed_at` is over 15 minutes old or missing; in the background, at most once per 5 minutes per context (the `.refresh.asked` mark), so it never blocks a session |
| when a frontend asks | `frontend.sh refresh`, rate-limited there |

`BATON_STATE_REFRESH=off` turns all of them off (tests that are not about it).

**Nothing polls the tracker.** These four are the only readers of it that run without a person
asking, and each is bounded: by a pull, by the sweep's interval and `--if-older`, by the hooks'
15-minute staleness and 5-minute ask mark, by the frontend's rate limit; and every full refresh is
single-flight. Everything that runs often reads the state directory instead: the session hooks
(`baton-hook <agent> event`, and the prompt-time decisions reminder, which reads the task file),
the `PreToolUse` guards (the identity carrier, never the tracker), `sweep-check.sh`, and every
frontend (fermata redraws from the files and asks `frontend.sh refresh` only on a person's
command). A new caller that runs on a timer or on every event reads these files, and asks for a
refresh through one of the four, rather than calling `tracker.sh` (jbh-pkdz). A session's own hooks read
the tracker only twice: the `get` at session start that confirms its task exists, and, at a turn end
that finished on a question nobody recorded, the detached `tracker.sh ask` (one fresh `get-many` of
that task before it writes).

**Session hooks.** Claude Code runs `hooks/run claude-code event` on `SessionStart`,
`UserPromptSubmit`, `PreToolUse` (every tool), `PermissionRequest`, `Notification`,
`PostToolUse` and `PostToolUseFailure` (the dialog tools only), `Stop`, `SubagentStart`,
`SubagentStop` and `SessionEnd`. kiro runs `hooks/run kiro event` on `UserPromptSubmit`,
`SessionStart`, `PreToolUse` (every tool), `Stop` and `SessionEnd`; it has no dialog tools,
notifications or sub-agent events, and its `PermissionRequest` is not used, because kiro fires it
under `--trust-all-tools` too. kiro fires its first `UserPromptSubmit` before `SessionStart`, and
no `SessionStart` on `--resume-id`, so for kiro the session start is a prompt to a session with no
file, or to one that ended or whose process is gone (a resume, `resumed: true`); its own
`SessionStart` then changes nothing. The agent's decoder turns each payload into a neutral event;
the rest is shared:

| neutral event | session | task (worker) | event line |
|---|---|---|---|
| session start | seat (`pid`, `tmux`, `branch`), `idle`; older sessions in the same seat ended; then the launch record it takes over removed | created if missing, from the identity carrier | `session-start` (not on compaction) |
| prompt | `working`, `last_prompt`, `turn_started_at`; `declared_state` null | `last_prompt` | `prompt`; `from: agent` for prompts the agent injected itself |
| tool call | `last_tool`, `tool_calls`; `working`, unless a sub-agent made the call or a dialog opened under 2 s ago is still up | `last_tool` | — |
| dialog tool (`AskUserQuestion`, `ExitPlanMode`) | `needs_input`, `waiting` | | `question`, one per question |
| dialog answered / dismissed | `working` / `idle` | | `answer` when answered |
| permission request | `needs_permission`, `waiting` | | `permission` |
| notification | `needs_permission`/`needs_input`, keeping an open `waiting` | | — |
| turn end | `idle`, `last_message`; a worker's `declared_state`, from the task file's `tracker.state.at` against `turn_started_at`; then a question in the final message that nobody recorded is recorded (below) | `last_message` | `turn-end` |
| sub-agent start / stop | | | `worker-start` / `worker-stop`, `worker_id` the agent's id |
| session end | `ended` | | `session-end` |

**The one tracker write the event hook makes.** At a turn end, a final message that ends with a
question in baton's format ([asking-questions.md](./asking-questions.md), "When a question was not
recorded") is recorded with `tracker.sh ask --by turn-end`, unless the session did so itself. It
runs detached, so the hook returns at once, and its `question` line is written by the tracker's
write-through like any other. kiro's `Stop` payload may carry no final message; the hook then reads
it from the end of the session's own `messages.jsonl`.

**The one thing the event hook prints.** On a prompt the person typed (not one the agent injected)
to a worker session, when the task file's `decisions` holds any that are not `resolved`, the hook
gives the session a short reminder: the task's unresolved decisions (ids, status, the question's
start; five at most, then a count), and how to record an answer given in the pane and resolve it,
or supersede it (asking-questions.md, "Answered in the pane"). Claude Code gets it as
`UserPromptSubmit` `additionalContext`, kiro as the hook's stdout. Every other event prints nothing.

Every event that touches the task also sets its `last_activity`, coalesced as above. Which context
and task a session belongs to is worked out once, at session start, from its launch directory
(`resolve-context.sh` and the identity carrier) and cached under `baton/hook/who/`. A session
matched only by a `default: true` context is outside every context and gets no state. A
sub-agent's description travels from the call that starts it to its `SubagentStart` through
`baton/hook/workers/`.

**The launch step.** `hooks/run launch --agent A --dir D -- <command…>` is at the front of every
`agent.sh launch-argv`/`resume-argv` argv given `--dir`. It runs `baton-hook launch --agent A --dir
D --pid $$`, which works out the context and task from `D` as a session's hook would
(`resolve-context.sh` and the identity carrier; nothing for a directory outside every context),
reads the pane from `$TMUX_PANE`, and writes the launch record; then the shim `exec`s the command,
so the agent keeps the pid. Whatever `baton-hook` does (missing, too old to know `launch`, failing),
the command runs. `hooks/run launch --agent A --dir D --record-only` is the same write with no
command and no pid, which `baton:start` runs before its launcher: it runs `baton-hook launch …
--record-only`, which reads no pane either (the caller is not in the agent's pane) and skips a
home launch. A `baton-hook` too old to know `--record-only` refuses it and writes nothing.
It always exits 0.

**Lifecycle skills.** Each calls `hooks/run state …`, which skips silently when the binary is
missing, and treats a failure as non-fatal:

| skill | writes |
|---|---|
| `baton:start` | `kind`, `agent`, `repo`, `branch`, `worktree`, and `tracker` from its `get`; `lifecycle` `start` |
| `baton:resume` | refreshes `kind`, `branch`, `worktree`, and `tracker` from its `get`; `lifecycle` `resume` |
| `baton:pr` | `lifecycle` `pr` (the change request reaches `branches` through the registry) |
| `baton:finish` | `lifecycle` `finish`, never creating the file |
| `baton:cleanup-worktrees` | `state remove`, after the worktree is removed |

`state write --tracker <json>` takes the `get` object as it is and writes the `tracker` part with
`observed_at` now. `state observe --context C --leaf L [--tracker <get>] [--decisions <decisions
--all>] [--branches <list-branches>]` is the tracker owner's write described above: each part given
is replaced whole with `observed_at` now, and nothing a skill or hook owns is touched.

**Reading, for scripts.** `hooks/run state sessions [--context C]` prints the live sessions (not
`ended`, not dead) of every context, or one, as the `{id, name, cwd, status, waiting_for}` array of
`agent.sh sessions` (`sweep.md`), with `leaf`, `context`, `agent` and `role` added. It writes
nothing, skips (and names on stderr) a file it can't read, and prints nothing at all without the
binary, which its callers read as "cannot tell".

`hooks/run state read [--context C]` prints the snapshots as they are, for scripts that judge
tasks (the sweep) or place sessions on them (`agent.sh sessions`): one `{context, summary, tasks,
unreadable}` per context with a directory (exactly one with `--context`). `summary` is
`context.json` (null when there is none), `tasks` every task file, and `unreadable` the
`{file, error}` of each file that could not be used, which is left out of the rest. An
older-schema file is skipped without a report, as above. It writes nothing, and prints nothing
without the binary.

`state write --workflow <json> --cause <text>` writes the derived workflow state and appends a
`transition` line when its phase, ball, `who` or flags changed. `state derive` is the derivation
itself (`workflow-state.md`); no skill writes its result here yet (W4 in
`docs/workflow-state-model.md`).

## Changing this contract

- Adding a field, an event kind or an enumeration value: edit this file and the `baton-state`
  types in the same change, keep `schema: 2`, and make readers tolerate its absence (older
  writers won't write it).
- Anything else (removing or renaming a field, changing a meaning or a file's place) is a new
  schema number, and a breaking change to every reader. Say so in the release notes, and cut over:
  readers of the new number only, writers that replace older files, pruning that deletes the rest.
  Schema 2 replaced schema 1 that way (baton 0.45.0): `title` and `driver` moved into `tracker`,
  `change` into `branches`, and `agent` became nullable.
