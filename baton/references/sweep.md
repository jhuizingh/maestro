# The sweep

A **sweep** looks over one context for things that have quietly stopped: an answer nobody acted
on, a worker sitting at a prompt, a date that has passed. It has two parts, kept apart on purpose:

- **`scripts/sweep-check.sh`** decides what is wrong. It is read-only and can be run any time, by
  anyone.
- **The `sweep` startup task** decides when to look. It is opt-in, and schedules the check in the
  home session.

## The check

```bash
sweep-check.sh [--context <file|->] [--format text|json] [--backlog count|off]
               [--today YYYY-MM-DD] [--now <ISO UTC>] [--stalled-after <hours>]
```

One line per problem, `<kind> <task id> <detail>`, most pressing kind first. Nothing to report
prints nothing.

| kind | reported when |
|---|---|
| `unreadable` | something could not be read, or was never read into the state directory, so one of the checks below is incomplete; the id is `-` when no single task is at fault |
| `answered` | a decision is `answered` but not resolved: the user is done, nobody has acted |
| `prompt` | a live session in a task's worktree is waiting at a prompt (a permission, a question) |
| `overdue` | an `until` before today: on a declared `blocked` or `waiting-until`, or on the registry entry of a `keep-task-open` task (read through `parked.sh`) |
| `stalled` | declared `working`, no live session in its worktree, and neither the task nor its state changed for 4 hours |
| `unknown` | the stored state or tracker status is unreadable; or `needs-decision` with no decision record (a legacy note: read it by hand); or in progress with no declared state, no live session, no unresolved decision, and not parked |
| `backlog` | one line, id `-`: how many open tasks are not active, from `context.json`'s `tasks.counts.backlog` (`state.md`), when there are any. It is the whole context's count, whoever the tasks are assigned to |

The backlog is reported as a count, not task by task: a task that is not active has no record, and
the sweep reads nothing but the state directory. `--backlog count` (the default) prints that line;
`--backlog off` leaves it out. `each` and `summary`, the spellings from when the backlog was judged
task by task, are still accepted and mean `count`, so a sweep scheduled with them keeps running.

`--format json` prints an array of `{kind, id, title, detail}`.

| exit | meaning |
|---|---|
| 0 | every check ran (with or without problems) |
| 1 | it could not run at all: usage, or no context |
| 2 | it ran, but something was `unreadable`; the output says what |

**What it reads.** baton's state directory (`references/state.md`), through `hooks/run state
read`: the context's `context.json` and its task records, each with the task as the tracker last
showed it, its decisions and its branches. That is all: it never reads the tracker or the forge.
It judges what the state directory holds, however old; keeping it current is the refresh's job,
not the sweep's. The scheduled sweep (session-start's `sweep` task) runs `state.sh refresh
--if-older 300` before it, so a tick reads the tracker only when nothing else (a session's hook, a
frontend, a pull) refreshed the context in the last five minutes.

**A failed read is a line, never a silence.** If the state directory cannot be read (no
`baton-hook` binary) there is one `unreadable` line and nothing else. Also `unreadable`, and the
rest still judged:

- a task file that does not parse (named by its file), or a record whose tracker part was never
  read;
- no `context.json` task list yet (only the tasks with a record are checked);
- a `needs-decision` task whose decisions were never read, or a parked one whose branches weren't;
- a task `context.json` lists as active that has no record: the state directory has not caught up
  with it;
- sessions that cannot be listed: `stalled` and `unknown` are then judged as if none were live.

**Read-only.** Tracker verbs used: none. It writes nothing to the state directory, does not
sync the tracker, never reads or backfills an identity carrier, and touches no session.

**Whose tasks.** Tasks assigned to somebody else are left out unless they carry `needs-decision`.
`context.json`'s `whoami.user` says who you are; if it is unknown, nothing is left out. A `prompt`
is reported for any task in this context, closed ones included, because the session is on this
machine.

**What it cannot see.** A background sub-agent has no session of its own, so a task that only a
sub-agent is working reads as `stalled` once nothing has changed for 4 hours. fermata reads
worker transcripts and does not have this gap.

## Live sessions: `agent.sh sessions`

The check needs to know which sessions are live and which are stuck at a prompt. It asks the
context's agent, through the agent seam (`references/agent.md`), so nothing else knows where it is
read from.

```bash
agent.sh --context <ctx> sessions
```

Prints a JSON array, one object per live session on this machine:

| field | value |
|---|---|
| `id` | the session's id |
| `name` | its display name, or `null` |
| `cwd` | its working directory |
| `status` | `working`, `idle`, `waiting` (at a prompt) or `unknown` |
| `waiting_for` | what it waits for (`permission: Bash: make`), when the backend says; else `null` |
| `leaf`, `context` | the task it works on, and that task's context; `null` when nothing places it |

A session is placed on its task by the session file's own `leaf` (baton's hooks set it from the
identity carrier at session start), else by the task record whose `worktree` holds the session's
cwd, the deepest one (`hooks/run state read`, every context). Without the `baton-hook` binary
nothing places a session the backend didn't, and it is listed with `leaf: null`.

Exit 0 with the array (`[]` means none are live), 1 when it cannot tell, 4 for no such backend. A
failure is never `[]`.

Underneath, each agent backend's `sessions` verb runs `scripts/sessions.sh list`, which runs the
executable `scripts/sessions/<type>.sh` for that agent. `$BATON_SESSIONS_TYPE`, when set,
overrides which one answers, whatever the context's `agent.type`: a deprecated override, kept for
tests. A status a backend does not recognise becomes `unknown`, never `idle`.

**Every agent reads baton's state directory** (`references/state.md`) through the `state` backend,
which runs `hooks/run state sessions`: the session files baton's hooks write, in every context on
this machine. A session is live while its status isn't `ended` and its `pid` is still running;
`needs_input` and `needs_permission` are both `waiting`, and `waiting_for` names which, with the
start of what it asked. Without the `baton-hook` binary nothing is written, so the backend fails
(`cannot tell`) rather than print `[]`, and the sweep reports an `unreadable` line until
`baton:doctor` installs it. A session started before the binary was installed has no file and is
not seen.

`kiro` adds kiro's own lease files to that, for a session the state directory doesn't know (one
started before kiro's `event` hooks were installed): a live lease the directory doesn't know is
listed with status `unknown`, and either source alone is enough to answer. `claude-code` (`claude agents --json`) remains only as an override.

## The `sweep` startup task

Opt in by adding it to `startup_tasks` in `context.yaml`:

```yaml
startup_tasks: [align, doctor, cleanup, status, sweep]   # every 30 minutes
startup_tasks: [align, doctor, cleanup, status, sweep 20m]
```

The interval is `10m`, `15m`, `20m`, `30m` or `60m`. `baton:session-start` runs the check once and
schedules it in the home session with the harness's own in-session scheduler. There is no daemon:
the schedule ends with the session, and the next `baton:session-start` sets it again. A context
that does not list `sweep` is never swept on a schedule.

A scheduled sweep reports. Acting on a line follows the context's `guidance.md`, like anything
else the home session does.
