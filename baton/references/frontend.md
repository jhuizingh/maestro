# The frontend command

A **frontend** is anything that shows baton's work to a person and lets them act on it: fermata,
a statusline, a menu-bar app. A frontend has exactly two ways into baton:

1. **It reads the state directory** ([`state.md`](./state.md)): every task, question, branch,
   change request and session it shows is there, with the time it was observed.
2. **It calls `scripts/frontend.sh`** for everything else: asking for fresher state, sending
   what the person typed, and the command line that reopens a session.

Nothing else. A frontend never runs `tracker.sh`, `forge.sh`, `agent.sh`,
`pr-review.sh`, `resolve-context.sh`, `task-identity.sh`, or a backend's own tool (`bd`, `gh`, `claude`,
`kiro-cli`), and never holds a context's configuration. That is what lets a frontend keep
working with the tracker off its PATH and no network, showing the last known state and its age,
and what keeps every tracker and forge rule in one place: baton.

```
 frontend ──reads──▶ ~/.local/state/baton/contexts/<context>/     (state.md)
    │
    └──calls──▶ frontend.sh ──▶ state.sh refresh       (tracker + forge → state files)
                            ──▶ tracker.sh reply|note|decide|resolve   (→ state files, write-through)
                            ──▶ agent.sh resume-argv
                            ──▶ task-identity.sh
```

A write made here reaches the state files the way every tracker write does: `tracker.sh` writes
the task's record after the write succeeds. A frontend never edits the files itself, and never
assumes its write landed until the files say so.

## Calling it

```
frontend.sh [--context <name>] <verb> [args...]
```

A frontend finds baton the way every caller does ([`locating-baton.md`](./locating-baton.md))
and runs `<baton>/scripts/frontend.sh`.

`--context` takes a context **name**: the `<context>` directory a state file sits in, and the
`context` field inside it. `frontend.sh` resolves it itself, from a neutral directory, so the
frontend's own working directory never chooses a different context. Every verb that touches a
tracker needs it; `version` and `session-names` don't, and `resume-argv` uses it when given.

Every verb prints **one line of JSON** on stdout when it succeeds (`resume-argv --format sh`
prints the command line instead). Errors go to stderr as one line of text; a frontend shows it
as it is.

### Exit status

| code | meaning | a frontend |
|---|---|---|
| 0 | done | |
| 1 | usage error, or the call failed | shows stderr; may retry later |
| 3 | no such task or decision | stops retrying: it is gone |
| 4 | unsupported: this baton has no such verb, or the context's tracker backend can't do it | stops offering the action |
| 5 | no such context | treats the context as gone |

3 and 4 mean what they mean at the tracker seam ([`tracker.md`](./tracker.md), "Exit status")
and are passed through from it unchanged.

## Versioning

`version` reports the interface number (`frontend`). A frontend runs it once at startup and,
against a number it was not written for, refuses to call any other verb, saying which baton it
found and which number it needs; it may go on showing the state files. Within one number:

- **Only additions.** A new verb, a new optional argument, a new field in an output object, a new
  `result` value. A frontend ignores fields it does not know, and treats a `result` it does not
  know as success.
- **A newer frontend on an older baton** checks `verbs` before offering an action. A verb the
  baton lacks exits 4 anyway.

Anything else (a verb or argument removed or renamed, a field removed or given a new meaning,
an exit status reassigned) is a new number, in the same change as every frontend in this repo
that calls it.

## The verbs

### `version`

```
frontend.sh version
```

```json
{"frontend": 1, "baton": "0.52.0", "verbs": ["version", "refresh", "reply", "note", "decide", "resolve", "resume-argv", "session-names"]}
```

`baton` is the plugin's version, for a frontend's "about" line and its error messages.

### `refresh`

```
frontend.sh --context <name> refresh [--task <id>] [--wait]
```

Asks baton to read the tracker and the forge again and rewrite the state files: the whole
context, or one task (`state.sh refresh`, which also runs at session start, after a tracker pull
and on each sweep). This is how a person's "refresh" key, and writes made on other machines,
reach a frontend.

- **Rate-limited.** At most one per scope every `BATON_FRONTEND_REFRESH_INTERVAL` seconds
  (default 30). A whole-context refresh counts for every task in it. A refresh inside the
  interval does nothing and says when the next one may run.
- **In the background** unless `--wait`: it returns at once, and the result arrives as the state
  files change. A frontend shows it by their `observed_at`, not by this call. `--wait` runs it
  in the foreground and returns when it finishes.

| `result` | fields | means |
|---|---|---|
| `started` | `context`, `task`, `at`, `log` | running in the background; its output goes to `log` |
| `done` | `context`, `task`, `at` | `--wait`: it finished |
| `throttled` | `context`, `task`, `next_after` | one ran too recently; nothing done |
| `failed` | `context`, `task`, `exit`, `log` | `--wait`: it failed (exit 1) |

`task` is null for a whole-context refresh. Exit 4 when this baton cannot refresh at all.

The throttle stamps and logs live under `${XDG_STATE_HOME:-~/.local/state}/baton/frontend/`,
which is not part of the state contract: a frontend never reads them.

### `reply`

```
frontend.sh --context <name> reply <task> <decision> --kind answer|question|reopen --text <text> [--by <who>] [--via <name>]
```

The person's input on one decision (a task file's `decisions.items[]`), typed in the frontend:

- `answer`: their answer. The decision becomes `answered`.
- `question`: they asked something about it. It stays `open`, with a pending question, for the
  orchestrator to answer.
- `reopen`: an `answered` decision goes back to `open`, because what was recorded as its answer
  did not answer it (input meant for something else, typed into the decision). The text says why.
  The earlier answer stays in `replies`. On a decision that is already `open` it changes nothing.

`--by` is who answered (default `user`); `--via` names the frontend (default `frontend`, for
example `fermata`), recorded with the reply. The text may be empty (an answer with nothing to
add). `response` is the orchestrator's kind and is refused here.

```json
{"result": "recorded", "context": "work", "task": "wk-12.3", "decision": "d4f2a91", "kind": "answer"}
```

Exit 3 for an unknown task or decision; exit 1 for a resolved one.

### `note`

```
frontend.sh --context <name> note <task> --text <text>
```

Appends free text to the task's notes: what the person typed when there was no decision to
answer. The text may not be empty.

```json
{"result": "recorded", "context": "work", "task": "wk-12.3"}
```

### `decide`

```
frontend.sh --context <name> decide <task> --id <decision> --question <text> [--option <text>]... [--rec <n>] --by <who>
```

Poses a decision on the task: for a frontend that sees a session ask a question in its own pane
and puts it where the person answers decisions. `--rec` is the 1-based recommended option.

The **frontend mints the id** (`d` and seven hex digits), so a retry after a lost answer cannot
pose the question twice: an id that is already on the task returns `exists` and changes nothing.

| `result` | means |
|---|---|
| `posed` | the decision was created |
| `exists` | a decision with that id is already on the task |

```json
{"result": "posed", "context": "work", "task": "wk-12.3", "decision": "d4f2a91"}
```

### `resolve`

```
frontend.sh --context <name> resolve <task> <decision> --outcome <text> --by <who>
```

Closes a decision the frontend posed once it no longer stands: the session moved past the
question, ended, or received the answer. `--outcome` says what happened.

```json
{"result": "resolved", "context": "work", "task": "wk-12.3", "decision": "d4f2a91"}
```

### `resume-argv`

```
frontend.sh [--context <name>] resume-argv <session-id> --agent <type> --dir <absolute path> [--format sh|json]
```

The command that reopens an agent session, from the agent seam ([`agent.md`](./agent.md),
`resume-argv`). `<session-id>` and `--agent` are the session file's `session_id` and `agent`;
`--dir` is where to run it (its `launch_dir`). With `--context`, the context's agent settings
apply; a session outside every context resumes without one.

`--format sh` (the default) prints one shell-quoted line, ready to type into a pane;
`--format json` prints the agent seam's launch object, `{"argv": [...], "args": [...], "prefix":
[...]}`. Either way the command starts with baton's launch step, which writes the provisional
session record before the agent starts ([state.md](./state.md), "launches/"): run it as it is, so a
reopened agent that never starts still shows.

### `session-names`

```
frontend.sh session-names --worktree <path>
```

The tmux session names baton gives the task in a worktree, current first, then the legacy name
(empty names left out). Empty when the path is not a baton worktree.

```json
{"names": ["export-csv-wk-12_3", "baton-wk-12_3-export-csv"]}
```

## Writing a frontend

- Run `version` at startup and check `frontend`.
- Render only from the state files; show every observed part's age from its `observed_at`, and
  "not read yet" for a part that is `null`.
- Offer `refresh` on a key, and call it when what is shown is older than the frontend likes; the
  rate limit makes calling it freely safe.
- Send every write through this command, and show the result when the state files catch up.
- Keep working when a call fails: the state files are still there.

`baton/scripts/test-frontend.sh` pins this contract: the verb list, context resolution by name,
the pass-through of each write and its exit status, `decide`'s retry safety, and the refresh rate
limit.
