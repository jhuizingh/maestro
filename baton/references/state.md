# The baton state directory

baton keeps the **live, machine-local** state of its tasks and sessions in a directory of plain
files. Agent hooks write what each session is doing; baton's lifecycle skills write what each task
is doing. Readers (fermata, a statusline, a menu-bar app, anything) watch the directory and render
it. They never open an agent's own files, and they never call into baton to do it.

This file is the contract: where the directory is, what is in it, the shape of every file, how
writers write and how readers read. **The format is the seam**: a reader written against this file
works whatever agent produced the state, which is the point (`docs/kiro-agent-plan.md` §4.1).

```
 Claude Code hooks ─┐                          baton skills: start · resume · pr · finish · cleanup
 kiro hooks ────────┤                                         │
                    ▼                                         ▼
          baton-hook <agent> event              baton-hook state write …
          (the agent's payload decoded here,    (lifecycle facts)
           and nowhere else)                                  │
                    └──────────────┬──────────────────────────┘
                                   ▼
        ${XDG_STATE_HOME:-~/.local/state}/baton/contexts/<context>/    ← THIS CONTRACT
          tasks/<leaf>.json          current state of each task with local work
          sessions/<session>.json    each session: home (no leaf) or worker (leaf)
          events/<leaf>.jsonl        append-only history of a task
          events/_home.jsonl         append-only history of the home sessions
                                   ▼
        readers: fermata, statuslines, anything — watch and render
```

**Status.** Written since baton 0.38.0 (phases 4b and 4d). The writer is the `baton-state` library
(`baton-state/` at the repo root), used by `baton-hook`: `baton-hook claude-code event` for the
session hooks, and `baton-hook state write | remove | prune` for the lifecycle skills. kiro sessions
write nothing yet: their decoder is phase 4f. fermata (0.4.0 on) is the first reader (phase 4e),
reading through the same library. baton's own reader is `baton-hook state sessions`, which
`agent.sh sessions` and the sweep use (since 0.41.0). Where this file says "the writer", it means
that library; a writer in any other language has to follow the same rules.

## What belongs here, and what doesn't

| here (live, local) | not here |
|---|---|
| which sessions are running, where (pane, process), and what each is doing | the task's description, notes and decisions: the **tracker** owns them (`tracker.md`) |
| the last prompt, last message, last tool, open question or permission | full transcripts: they stay in the agent's own store (an optional pointer is allowed, below) |
| lifecycle facts baton's skills observed (branch, worktree, the change request it opened) | anything about other machines or other people's tasks |
| the derived workflow state and the dated inputs it came from | configuration: that is `context.yaml` |
| history of turns, questions, workers and transitions | |

The tracker is the durable, shared record; this directory is what is happening on this machine
right now. **The title is the only descriptive tracker field copied in**, for display. A reader
joins the two by leaf id, reading the tracker through `tracker.sh` as it does today.

## Where it is

```
${XDG_STATE_HOME:-$HOME/.local/state}/baton/contexts/<context>/
```

- `<context>` is the context's `name` from `context.yaml`. The schema restricts it to
  `^[a-z0-9][a-z0-9-]*$`, so it is used as a directory name as is.
- A reader lists `contexts/` to find every context with state on this machine. A context directory
  with nothing in it means "no live state", not an error.
- **Other names under `baton/` are not part of this contract.** `baton/hook/` (the once-per-session
  markers of `baton-hook` and its `hooks/run` shim) already lives there; that is why contexts sit one level down
  rather than directly under `baton/`.
- A writer and a reader must resolve `XDG_STATE_HOME` the same way. A reader started by launchd or
  systemd should be given the user's `XDG_STATE_HOME` if it is set at all.
- Directories are created by the writer on first use, mode `0700`; files are `0600`. Prompts and
  messages can carry anything a user typed.
- Nothing is written for a session that belongs to no context (an agent session outside any baton
  workspace or worktree).

### File names

Ids come from trackers and agents, so they are encoded before they become file names:

- **encode(id)**: every byte outside `A-Z a-z 0-9 . -` is written `%XX` (upper-case hex), and a
  leading `.` is written `%2E`. `_` and `%` are therefore always encoded. `jbh-ljp4.1` stays
  `jbh-ljp4.1`; `DOT/1234` becomes `DOT%2F1234`.
- **A name starting with `_` is never an encoded id**, so baton reserves those names for itself
  (`events/_home.jsonl`).
- **A name starting with `.` is never a state file.** Writers use dot names for temporary files and
  locks, and readers skip them.
- **The id inside the file is authoritative.** A reader takes `leaf` or `session_id` from the
  content and never decodes a file name to learn it.

## Rules every file follows

### Schema version

Every JSON file, and every line of every `.jsonl` file, carries `"schema": 1` as an integer.

- **Within a version, fields are only ever added.** A field is never removed, renamed or given a
  new meaning, and the value sets of the enumerations below only grow. This is the rule fermata's
  `/v1` API already follows.
- **Readers ignore fields they don't know**, and treat an enumeration value they don't know as
  `unknown` (for `status`, the reader shows it as text and assumes nothing).
- An incompatible change is a new number. A reader that meets a `schema` higher than it supports
  skips that file or line, says so once, and carries on with the rest. A writer never writes two
  versions of one file side by side.
- Every field listed below is always present unless the table says *optional*. "Optional" means
  the key may be missing; a reader treats a missing key and `null` alike.

### Times and text

- Times are RFC 3339 UTC strings with a `Z` and second precision or finer:
  `2026-12-03T18:08:05Z`.
- Free text (prompts, messages, question text) is stored as written, capped at **16 KiB** of UTF-8
  (cut on a character boundary). A capped value is accompanied by `"<field>_truncated": true`.
  Readers render the text as text: it is never markup, a command or an instruction.

### Writing a snapshot file (`tasks/`, `sessions/`)

1. Take the file's lock: an advisory exclusive `flock` on `.<name>.lock` beside it (created if
   missing, never deleted while the directory exists).
2. Read the current file, if any, and change only the fields this write owns (below). A writer
   that finds a file with a higher `schema` than it supports leaves it alone and reports it.
3. **If nothing a reader shows changed, stop.** A file is rewritten only when a value changes, so a
   watcher wakes only for real changes. `last_activity` and `updated_at` are coalesced: a write
   whose only change is to them happens at most once a minute.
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
  finds the `answer` or `question` lines behind it already in the log. (Writers before baton
  0.40.0 appended after.)
- A reader that acts on lines once should key what it has read by the file's identity (device
  and inode), not its path: rotation renames `_home.jsonl` to `_home.1.jsonl` without changing
  the file, and a read offset kept by identity carries across the rename.

### Who owns which fields

Each field of a snapshot has **one owner**: either the session hooks (`baton-hook <agent> event`)
or the lifecycle skills (`baton-hook state write`). Because a write changes only the fields it
owns, under the lock, the two writers never undo each other, and a reader cannot tell (and doesn't
need to know) which one wrote a field. The tables below give the owner of each field: **hook**,
**skill**, or **derive** (written by the workflow derivation, from either writer).

## `tasks/<leaf>.json`

The file a reader mostly wants. It exists while the task has local work on this machine: from
`baton:start` (or the first hook event from a worker session on the task, whichever comes first)
until `baton:cleanup-worktrees` removes the worktree.

```json
{
  "schema": 1,
  "leaf": "jbh-ljp4.1",
  "context": "jbh",
  "kind": "task",
  "title": "State directory format: references/state.md",
  "driver": "Jonathan Huizingh",
  "agent": "claude-code",
  "repo": "maestro",
  "branch": "jbh-ljp4.1-state-dir-format",
  "worktree": "/Users/jh/code/maestro-worktrees/jbh-ljp4.1-state-dir-format",
  "change": {"forge": "github", "repo": "jhuizingh/maestro", "number": 91, "url": "https://github.com/…/pull/91",
             "opened_at": "2026-12-03T20:15:00Z"},
  "last_prompt": "run baton:resume",
  "last_message": "The contract is written; opening the PR next.",
  "last_tool": "Bash",
  "last_activity": {"at": "2026-12-03T20:16:02Z", "what": "tool: Bash", "source": "hook:claude-code"},
  "workflow": null,
  "created_at": "2026-12-03T18:10:00Z",
  "updated_at": "2026-12-03T20:16:02Z"
}
```

| field | type | owner | meaning |
|---|---|---|---|
| `schema` | `1` | | |
| `leaf` | string | skill | the tracker id of the leaf task. Authoritative over the file name |
| `context` | string | skill | the context name, equal to the directory's |
| `kind` | `task` \| `review` | skill | `review` for a review of somebody else's PR (`pr-review`), as `TASK_KIND` in the identity carrier |
| `title` | string | skill | the tracker title, for display only. Refreshed when a skill reads the task |
| `driver` | string \| null | skill | who must act when the ball is `me`: the assignee, else whoever claimed it (`workflow-state-model.md`) |
| `agent` | string | skill | the `agent.type` that owns the worktree (`claude-code`, `kiro`) |
| `repo` | string \| null | skill | the member repo's name, as in `context.yaml` |
| `branch` | string \| null | skill | the task's branch |
| `worktree` | string \| null | skill | absolute path of the task's worktree |
| `change` | object \| null | skill | the change request baton opened or adopted: `forge`, `repo`, `number`, `url` (as in the forge seam's change object, `references/forge.md`) and `opened_at`. Its identity only; its observed state is a workflow input |
| `last_prompt` | string \| null | hook | the last prompt a person (or a reader on their behalf) gave a session on this task |
| `last_message` | string \| null | hook | the end of the last turn's final message |
| `last_tool` | string \| null | hook | the agent's name for the last tool called |
| `last_activity` | object | hook, skill | the newest activity of any kind: `at`, `what` (short text), `source` (as in events) |
| `workflow` | object \| null | derive | phase, ball, flags and their dated inputs; null until the derivation exists. Below |
| `created_at`, `updated_at` | time | | |

**Sessions are not listed in the task file.** A session file names its `leaf`, and that is the
only copy of the link; a reader finds a task's sessions by that field. (The derivation keeps its
own dated snapshot of the session facts it used, under `workflow.inputs`, which is an input record
rather than a second copy.)

### `workflow`

The workflow state model ([`workflow-state.md`](./workflow-state.md)) defines the contents: its
derivation's `phase`, `ball`, `who`, `until` and `flags`, with the inputs it was given. This
contract fixes the envelope:

```json
"workflow": {
  "phase": "in-review", "ball": "reviewer", "who": ["sam"], "until": null,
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
  lowercase values of the forge seam's change object (`references/forge.md`): `state`, `draft`,
  `merged_at`, `mergeable`, `checks`, `review_decision`, `review_requests`. Its identity is the
  top-level `change`.

## `sessions/<session>.json`

One file per agent session baton knows about: a worker session on a task, or a home session. It is
what joins a pane to a task, and lets a reader type into the right place.

```json
{
  "schema": 1,
  "session_id": "9a1c…",
  "agent": "claude-code",
  "role": "worker",
  "leaf": "jbh-ljp4.1",
  "context": "jbh",
  "pid": 41234,
  "launch_dir": "/Users/jh/code/maestro-worktrees/jbh-ljp4.1-state-dir-format",
  "cwd": "/Users/jh/code/maestro-worktrees/jbh-ljp4.1-state-dir-format",
  "branch": "jbh-ljp4.1-state-dir-format",
  "tmux": {"session": "jbh-ljp4.1", "window": "0", "pane": "0", "pane_id": "%17"},
  "status": "needs_input",
  "waiting": {"kind": "question", "text": "Which layout?", "since": "2026-12-03T20:10:00Z"},
  "last_prompt": "run baton:resume",
  "last_message": "Which layout do you want?",
  "last_tool": "Bash",
  "tool_calls": 57,
  "transcript": {"format": "claude-code-jsonl", "path": "/Users/jh/.claude/projects/…/9a1c….jsonl"},
  "started_at": "2026-12-03T18:10:04Z",
  "idle_since": null,
  "ended_at": null,
  "updated_at": "2026-12-03T20:10:00Z"
}
```

All fields are owned by the hooks.

| field | type | meaning |
|---|---|---|
| `schema` | `1` | |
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
process, as fermata does today for `/clear`.

## `events/<leaf>.jsonl` and `events/_home.jsonl`

What a reader shows as history: turns, questions, workers, lifecycle steps and workflow
transitions. A task's events go to `events/<leaf>.jsonl`; home sessions' events (no leaf) go to
`events/_home.jsonl`. With these a reader's conversation and recap views need no transcript.

Every line has this envelope:

| field | type | meaning |
|---|---|---|
| `schema` | `1` | |
| `kind` | string | below. A reader skips a kind it doesn't know |
| `at` | time | when baton recorded it |
| `source` | string | who wrote it: `hook:<agent>` (`hook:claude-code`), `skill:<name>` (`skill:pr`), or `refresh` |
| `session_id` | string \| null | the session it came from, if any |
| `leaf` | string \| null | the task (null in `_home.jsonl`) |

and the kind's own fields:

| `kind` | fields | written when |
|---|---|---|
| `session-start` | `role`, `agent`, *optional* `resumed` (bool) | a session starts or is resumed |
| `session-end` | `reason` (string \| null) | a session ends, or is replaced in its pane |
| `prompt` | `text`, `from` (`person` \| `reader` \| `agent` \| `unknown`) | a prompt is submitted. `reader` is a reader typing on the person's behalf (fermata); `agent` is a prompt the agent queued itself; `unknown` when the hook can't tell |
| `turn-end` | `message` (the end of the final message), *optional* `tool_calls` (in this turn) | a turn finishes |
| `question` | `text`, `options` (list), *optional* `decision`, `tool` | the session asks the person something |
| `answer` | `text`, *optional* `decision`, `from` (`person` \| `reader`) | the question is answered |
| `permission` | `text`, *optional* `tool`, `resource` | the session asks for a permission |
| `worker-start` | `worker_id`, `description`, *optional* `agent_type` | a background or sub-agent is started |
| `worker-stop` | `worker_id`, *optional* `report` (its final text) | it finishes |
| `lifecycle` | `step` (`start` \| `resume` \| `pr` \| `finish` \| `cleanup` \| …), `detail` (string) | a baton skill acts on the task |
| `transition` | `from`, `to` (each `{phase, ball, who?, flags?}`), `cause`, *optional* `occurred_at` | the derived workflow state changes (`workflow-state-model.md`, "Transitions are tracked") |

**Raw hook events are not logged.** A tool call or a status flip changes the session snapshot;
only the kinds above become lines. That keeps a busy day's log for one task in the tens of
kilobytes.

`_home.jsonl` is the one log with no task to be removed with. The writer caps it: when it passes
**1 MiB**, the next append renames it to `_home.1.jsonl` (replacing any older one) and starts a new
`_home.jsonl`. A reader that wants more history reads `_home.1.jsonl` first.

## Removal

- **A task's files go when its worktree goes.** `baton:cleanup-worktrees`, after removing the
  worktree (and, from W4, after writing the task's summary note to the tracker), deletes in this
  order: the task's session files, `events/<leaf>.jsonl`, then `tasks/<leaf>.json`. Its locks
  (`.<name>.lock`) go with them.
- **A reader treats a vanished task file as "finished"**, never as an error. A task that is
  finished but not yet cleaned up still has its file, with `workflow.phase` `done`.
- **Home session files** are pruned by the writer at each home session start: an `ended` or dead
  home session older than **7 days** is deleted.
- **Worker session files** whose task file is already gone (a crash between deletes) are deleted
  by the same pruning.
- Nothing else deletes from the directory. Removing a whole `contexts/<context>/` by hand is safe:
  it means "nothing live", and writers recreate it on their next write.

## Reading it

A reader:

1. Lists `contexts/*/` and, in each, `tasks/`, `sessions/` and `events/`, skipping names that start
   with `.`.
2. Parses each snapshot, skipping (and reporting once) a file with an unsupported `schema` or
   that doesn't parse.
3. Joins sessions to tasks by `leaf`, and tasks to the tracker by `leaf` through `tracker.sh`.
4. Derives `dead` from `pid` as above, and shows the age of anything dated.
5. Watches the directories (FSEvents, inotify, or polling) and re-reads a file when a rename lands
   on it. Event logs are read from the last offset.

A reader writes nothing here. Anything it does on the person's behalf (typing into a pane,
answering a decision) is recorded by the hooks and skills that see it happen, so the directory
stays a record of what happened rather than of what a reader intended.

## How baton writes it

Not part of the contract (a reader needs none of this), but where each value comes from.

**Session hooks.** Claude Code runs `hooks/run claude-code event` on `SessionStart`,
`UserPromptSubmit`, `PreToolUse` (every tool), `PermissionRequest`, `Notification`,
`PostToolUse` and `PostToolUseFailure` (the dialog tools only), `Stop`, `SubagentStart`,
`SubagentStop` and `SessionEnd`. The agent's decoder turns each payload into a neutral event; the
rest is shared:

| neutral event | session | task (worker) | event line |
|---|---|---|---|
| session start | seat (`pid`, `tmux`, `branch`), `idle`; older sessions in the same seat ended | created if missing, from the identity carrier | `session-start` (not on compaction) |
| prompt | `working`, `last_prompt` | `last_prompt` | `prompt`; `from: agent` for prompts the agent injected itself |
| tool call | `last_tool`, `tool_calls`; `working`, unless a sub-agent made the call or a dialog opened under 2 s ago is still up | `last_tool` | — |
| dialog tool (`AskUserQuestion`, `ExitPlanMode`) | `needs_input`, `waiting` | | `question`, one per question |
| dialog answered / dismissed | `working` / `idle` | | `answer` when answered |
| permission request | `needs_permission`, `waiting` | | `permission` |
| notification | `needs_permission`/`needs_input`, keeping an open `waiting` | | — |
| turn end | `idle`, `last_message` | `last_message` | `turn-end` |
| sub-agent start / stop | | | `worker-start` / `worker-stop`, `worker_id` the agent's id |
| session end | `ended` | | `session-end` |

Every event that touches the task also sets its `last_activity`, coalesced as above. Which context
and task a session belongs to is worked out once, at session start, from its launch directory
(`resolve-context.sh` and the identity carrier) and cached under `baton/hook/who/`. A session
matched only by a `default: true` context is outside every context and gets no state. A
sub-agent's description travels from the call that starts it to its `SubagentStart` through
`baton/hook/workers/`.

**Lifecycle skills.** Each calls `hooks/run state …`, which skips silently when the binary is
missing, and treats a failure as non-fatal:

| skill | writes |
|---|---|
| `baton:start` | `kind`, `title`, `driver`, `agent`, `repo`, `branch`, `worktree`; `lifecycle` `start` |
| `baton:resume` | refreshes `title`, `kind`, `driver`, `branch`, `worktree`; `lifecycle` `resume` |
| `baton:pr` | `change` (opened now, or adopted); `lifecycle` `pr` |
| `baton:finish` | `lifecycle` `finish`, never creating the file |
| `baton:cleanup-worktrees` | `state remove`, after the worktree is removed |

**Reading, for scripts.** `hooks/run state sessions [--context C]` prints the live sessions (not
`ended`, not dead) of every context, or one, as the `{id, name, cwd, status, waiting_for}` array of
`agent.sh sessions` (`sweep.md`), with `leaf`, `context`, `agent` and `role` added. It writes
nothing, skips (and names on stderr) a file it can't read, and prints nothing at all without the
binary, which its callers read as "cannot tell".

`state write --workflow <json> --cause <text>` writes the derived workflow state and appends a
`transition` line when its phase, ball, `who` or flags changed. `state derive` is the derivation
itself (`workflow-state.md`); no skill writes its result here yet (W4 in
`docs/workflow-state-model.md`).

## Changing this contract

- Adding a field, an event kind or an enumeration value: edit this file and the `baton-state`
  types in the same change, keep `schema: 1`, and make readers tolerate its absence (older
  writers won't write it).
- Anything else (removing or renaming a field, changing a meaning or a file's place) is
  `schema: 2`, and is a breaking change to every reader. Say so in the release notes.
