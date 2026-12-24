# fermata — design

A terminal dashboard for one-orchestrator, many-workers Claude Code work. It is the main place to see
every in-flight task, answer what is waiting on you, and steer work, so nothing depends on scrolling
back through a chat. (A fermata is the mark that holds a note until the conductor releases it, which
is what a task waiting on you is.)

Status: M1–M4 built, 2026-11-12. Scope modes (one context / all contexts) added 2026-11-16.
ccmon's Python hooks ported into `fermata hook` and shipped as the `fermata` plugin, 2026-11-20;
retired for baton's state directory, which fermata now reads, in fermata 0.4.0 (2026-12-04).
ccmon's remaining jobs (dead-session cleanup, snapshots, the jump-to-dashboard key) moved into
fermata and every session action checked against live sessions, 2026-11-21. Split into an engine and
clients, with an optional HTTP server on loopback, 2026-11-24. Local to this machine; no remote. See
"As built" at the end for the refinements made while building.

## Goals

1. **Tasks first.** List every task in flight (in progress, or with a declared state or an open decision), ordered so that the item that most needs you is on top.
2. **One panel per task.** Show the ticket, epic, PR and checks, done and next, and history. Open any
   of them in the browser with one key.
3. **Answer and steer in place.** Type the answer to a waiting question, or the next instruction for a
   task, without switching sessions.
4. **Priority streams.** Pin tickets or epics. Anything in a pinned stream that needs you always sorts
   to the top.
5. **Replace ccmon.** Show live sessions with status, jump to them, quick-reply, send prompts, view
   logs, and close and reopen them, so `claude-monitor/dashboard.py` can be retired.

## Non-goals

- No knowledge of any specific ticket system, org or workflow in the core: no JIRA, no ticket-notes
  layout, no `jira-` labels. Those come in through per-context adapters (below).
- No changes to baton's `context.yaml` schema, and no task/ticket knowledge added to ccmon. baton's
  code changes only where fermata needs something its state files or `frontend.sh` do not give:
  that is added to the state format and written by baton, never fetched by fermata (the
  mine/everyone filter's `whoami` is one such field).
- No outward actions of its own: no pushing, merging, commenting or ticket transitions. fermata
  relays instructions and answers; the orchestrator and its approval gates do the acting.
- No *required* server or daemon, and no remote access. Everything comes from local files (baton's state
  directory, a context's adapter, transcripts), tmux and baton's `frontend.sh`; the optional server listens on loopback only, behind one local token. See "Client and server".

## Concepts

| Concept | Generic meaning | Source |
|---|---|---|
| Context | A baton context: tracker, member repos, workspace repo | `~/.config/baton/registry.yaml` → each workspace's `context.yaml` |
| Task | A tracker leaf: id, title, status, assignee, labels, notes, declared state | its task file in baton's state directory (`tasks/<leaf>.json`, its `tracker` part; baton `references/state.md`) |
| Declared state | Where a not-closed task stands, from baton's closed vocabulary (`waiting-on-me`, `waiting-on-action`, `working`, `waiting-on-review`, `blocked`, `paused`, `waiting-until`, `done-pending-cleanup`), with its `on`/`until`/`why`/`next`, who set it and when | the task file's `tracker.state` (baton `references/declared-state.md`) |
| You | The name `claim` assigns tasks to, per context | the context's `context.json` (`whoami.user`) |
| Links | Ticket, epic, PR, plus any extra URLs | ticket/epic: context adapter; worktree, branches and PR: the task file (`worktree`, `branches.items[]` with each one's `change`) |
| Progress | One-line status, done, next, checklist count | context adapter (files), latest worker report |
| Prompt | The dialog open in a session's pane right now: a question, permission, plan or elicitation dialog. An idle session with no dialog asks nothing (what it waits on is its task's declared state). A question in a task worktree is also recorded as a decision | the session's `waiting` in baton's state directory (see "Prompts") |
| Decision | A question waiting on you, with an id, options, a recommendation and a status (open, answered, resolved); a task can hold several. Each unanswered legacy `DECISION` note still counts | the task file's `decisions.items[]` |
| Review waiting | A `pr-review` task whose review is still waiting on you, or whose state could not be read | the task file's `review` (`pending`, `why`): baton's verdict, written when it refreshes the state |
| Session | A live or closed agent session (Claude Code or kiro) in a baton context | baton's state directory (`sessions/*.json`, `events/*.jsonl`; baton `references/state.md`), read through `baton-state`; tmux |
| Turn | One prompt to an orchestrator session and everything up to the next one, as a pointer into its transcript plus the tasks it is about and the tasks it wrote to | fermata's turn records (`turns/*.json`), written when the session's event log shows a turn end |
| History | Notes, worker reports, session events, transcripts | the task file's `tracker.notes`, the state directory's event logs, session transcripts |

**fermata reads files; baton talks to the tracker and the forge.** Everything above that comes
from a tracker or a forge is in baton's state directory (schema 2, `references/state.md`), and
fermata reads nothing else of theirs: no `tracker.sh`, `forge.sh`, `pr-review.sh`, `bd` or
`gh`, and no network. For anything else it calls `scripts/frontend.sh`, baton's frontend
interface (`references/frontend.md`, interface 1): `refresh` to ask baton to read again, `reply`,
`note`, `decide` and `resolve` to record what the user typed or a session asked, and
`resume-argv`. `baton/scripts/test-fermata-frontend.sh` fails CI on anything else. With the
tracker or the network down, fermata shows the files as baton last wrote them, with their age.

## Information architecture

fermata has one axis for *what kind of thing* you look at (the views: Tasks, Decisions,
Sessions) and a separate one for *whose* things: the **scope**. They never mix: no view is a
context, and no context choice is a view.

**Scope modes.** There are exactly two, and every list view obeys the current one.

| Mode | Shows | Header |
|---|---|---|
| **All contexts** (the default) | every context's items, grouped under one heading per context | `all contexts` |
| **One context** | only the chosen context's items, with no headings | `context: <name>` |

- **Contexts are never interleaved.** In all-contexts mode each list is cut into one block per
  context, in registry order (the order of `~/.config/baton/registry.yaml`), and each block opens
  with a heading row: `── <name> · <n> tasks · <k> need you ──` (Decisions and Sessions name
  their own counts). Registry order is fixed on purpose, so a context's block does not jump
  around as its tasks change state; urgency is shown inside each block, and by the header count.
  A context with nothing to show in a list gets no heading in that list (the picker still lists
  it). Heading rows are not selectable: `j`/`k` step from the last item of one block to the first
  of the next.
- **Within a block** the order is the view's usual order (the task sort under "Sort", decisions
  likewise, sessions in ccmon's order).
- **Keys**, from Tasks, Detail, Decisions and Sessions:
  - `M` switches mode. Going to one-context mode reuses the last context picked; if none has been
    picked yet, it opens the picker.
  - `C` opens the **context picker**: one row per context with its tasks, need-you count,
    decisions and sessions. `Enter` switches to one-context mode on that context and returns to
    the view you came from; `Esc` returns without changing anything. The picker only chooses a
    context; it has no "all" row, because choosing the mode is `M`'s job.
  - `[` / `]` step to the previous / next context while in one-context mode (no-op otherwise).
  - `fermata --context <name>` starts in one-context mode on that context.
- **What belongs to a context.** A task: its tracker's context. A decision: its task's. A
  session: the context of the task whose worktree it runs in; else the context baton resolves
  its directory to, by `resolve-context.sh`'s cwd rungs: a context's own workspace or `home`,
  then its `member_repos` (globs allowed), each including its `-worktrees` sibling, ties to the
  first registered. fermata mirrors those two rungs in `config::context_of_path` rather than
  running the script per session on every redraw; baton's script owns the rule. The `default`
  rung is not used: a session in none of these directories belongs to no context. In
  all-contexts mode those sit in a final `── other ──` block; one-context mode hides them.
- **Counts follow the scope.** The tab counts (decisions, sessions) and "need you" count only the
  scope's items. In one-context mode, items needing you in other contexts are not hidden
  silently: the header adds `+N elsewhere`.
- **Selection, filters and detail** are unaffected by the scope's mechanics: a filter narrows
  the scoped list, selection stays on its item when the mode or context changes (falling back to
  the clamped row, as for any list change), and an open detail stays open. In the wide detail
  layout the left column is the scoped list, with the same headings.
- **Not scoped:** Task detail, the viewer and Help show one item or none, so the scope does not
  apply. `--dump` is not scoped either; it always prints every context.

**Mine or everyone.** Within the scope, the Tasks list shows only **your** tasks by default. In
a shared tracker most in-progress tasks belong to other people, and listing them all buries
yours. `u` switches between **mine** and **everyone**. The setting is not saved, so fermata
always starts on mine.

- **Who you are** is the context's `context.json` `whoami.user`, which baton asks the tracker
  for (`tracker.sh whoami`: the name `claim` assigns tasks to). No name is configured or
  hardcoded. Null, or a context baton has not read yet, leaves you **unknown** in that context.
- **A task is yours** when any of these holds:
  - its `assignee` is you (trimmed, ignoring case);
  - it has no assignee: nobody else owns it, and leaving it out would hide orphaned work;
  - it is waiting on you, whoever the assignee is: needs you (an unanswered decision, or its
    live session is asking) or a review waiting on you;
  - you are unknown in its context. fermata never guesses, so that context shows everyone.
- **Nothing disappears silently.** In mine mode the header says `mine`, plus `· N hidden` when
  the filter hides any of the scope's tasks, and `· everyone in <ctx>` for each context where you
  are unknown. Each context heading in all-contexts mode adds `· N hidden`, and so does that
  context's row in the context picker. In everyone mode the header says `everyone`.
- **What it touches.** Only the Tasks list, its wide-detail column, and the counts drawn from
  them (list title, headings, the picker's task count). Every task that needs you is yours by the
  rule above, so the Decisions view and the "need you" and `+N elsewhere` counts are the same in
  both modes. Sessions are this machine's, so they are not filtered. `--dump` is unfiltered and
  carries each task's `assignee` and each context's `me`.

### Screens and keys at a glance

| Screen | Reached by | Scoped | Shows |
|---|---|---|---|
| Tasks (home) | `t` | yes | tasks in flight: yours, or everyone's (`u`); flat, or a tree under their ancestors (`T`) |
| Task detail | `Enter` on a task or decision | — | one task, its timeline |
| Decisions | `d` | yes | decisions waiting on you; flat, or a tree under their tasks (`T`) |
| Sessions | `s` (`X` closed) | yes | live (or closed) Claude sessions |
| Context picker | `C` | — | the contexts, to choose one |
| Conversation | `v` in the task detail | — | one task's turns, decisions, workers and notes in time order |
| Viewer | `Enter` on a timeline item, `l`, `v` | — | a note, log or transcript |
| Help | `?` | — | keys, and the build (version, commit, build time) in its title |
| Health | `H`, or the header's `⚠ N sources degraded` | — | each external source per context: last success, last error, data age |

## Views

- **Tasks** (home). One row per task in flight (see "Which tasks load") in the scope that is yours (or everyone's after
  `u`; see "Mine or everyone"): priority marker, state badge
  (needs you / review requested / review ? / overdue / worker running / interactive / waiting on CI / ready to merge / parked),
  task id, title (plus "waiting on X until D" on a parked or overdue row), ticket, PR number with
  check summary, parent (the parent task's id and title, from the task file's
  `tracker.ancestors`), checklist progress, and `active`: how long ago the task last had activity
  (below). The parent column sits
  after PR so the sort letters stay where they were (`P`R keeps `p`; parent takes `r`). In tree
  mode (`T`, see "Tree mode") the parent column is left out, since the tree shows the parent;
  its sort letter still works.
  - Sort order (within each context's block in all-contexts mode): reviews of other people's PRs that are waiting on you (or whose state is unknown), then needs-you in a
    pinned stream (by pin order), then any other needs-you, then overdue parked tasks, then the
    rest of the pinned streams, then everything else by most recent change.
  - **Last activity** (`active`, sort letter `a`; it replaced `age`, which mixed tracker writes,
    branch updates, session and worker times inside fermata). It is baton's data, read as written:
    the task file's `last_activity` (the newest local work, set by baton's hooks and skills, with
    `what` and `source`), or the tracker's `updated_at` when that is newer (a change made on
    another machine or by another tool: `tracker updated`). A file the tracker owner made
    (`what: created`, no `source`) is not activity. `-` when neither is known. The default order
    still uses the newest change of any kind (`last_change`), as the API does.
- **Task detail** (Enter on a task).
  - Header: ticket (key, title, status), epic, PR (state, review decision, checks).
    Two trails sit under the title when there is something to show:
    - `local`: the task's tree in the tracker, root first and ending at the task
      (`wk-40 Billing exports › wk-41 Retry exports › wk-41.1`), from `tracker.ancestors`. An
      ancestor baton could not read shows `(not read)`, and a walk cut short (a loop, or deeper
      than 16) starts with `…`.
    - `remote`: the ticket's chain in its own tracker, root first, from the adapter's
      `TicketInfo.ancestors`, ending at the ticket; `· inherited from <id>` when the ref the key
      came from is an ancestor's (`tracker.remote.from`). Local and remote never mix: the remote
      tracker never sees the local tasks split under its ticket.
    An `active` line then says when the task last had activity and what it was
    (`5m ago — tool: Bash (hook:claude-code)`), above the `read` ages.
  - Keys: `o` ticket, `e` epic, `p` PR, `c` failing or latest CI run, `w` go to the task's session,
    `W` open the worktree in a new tmux window.
  - `w` (also on the Tasks and Decisions lists) switches the client to the pane an answer to the
    task would be delivered to now: it reads the task's `route` (the same routing plan delivery
    uses) and resolves that session's pane as under "Pane resolution". So it is the task's live
    Claude pane (`Session`), else, when its agent was launched and hasn't started, that agent's
    pane (`Launch`: where a trust prompt may be waiting; see "Launches"), else the orchestrator's
    (`Orchestrator`, and the status line says so), and `w` and delivery cannot disagree. With neither (`Note`) it opens nothing and says
    there is nowhere to go; `W` is the explicit way to a fresh window. Outside tmux there is no
    client to move, so it shows the `tmux attach -t …` command instead.
  - Body: every unresolved decision (id, question, options, recommendation, state and age, your
    pending question or answer); done / next; checklist. With several, `▶` marks the one input goes to.
  - Timeline: tracker notes, worker reports, session log lines (prompts, notifications, stops), newest first.
    It is split in two: the item list on top, and below it the full text of the highlighted
    item, wrapped, which changes as the highlight moves (`J`/`K` scroll it). Enter on an item
    opens it in the viewer, and on a transcript opens the transcript viewer. A turn that wrote to
    the task without being about it is an `unattributed` item.
  - `v` opens the **Conversation**: what was said about this task, oldest first, cut out of the
    one orchestrator session that also talks about every other task. See "Conversation".
- **Context picker** (`C`). The contexts, with their counts; Enter shows only that one. See
  "Information architecture".
- **Decisions.** One row per unresolved decision, grouped by context, in task priority order.
  A prompt open in a task's session (a question, a permission dialog, or a session that stopped to
  wait for you) is a row too, with its text, and `Enter` goes to its pane (see "Prompts").
  Open ones need you. An answered one stays listed, dimmed, as "answered N ago, waiting on the
  orchestrator" (yellow after 30 minutes) until the orchestrator resolves it. Number keys pick an
  option; `a` types a free-form answer; `Q` asks a question instead. `U` on an answered one
  sends it back to open, when what was recorded as its answer was about something else (an
  instruction typed while the row was selected): baton records a `reopen` reply through
  `frontend.sh reply --kind reopen`, the earlier answer stays in its replies, and nothing is
  typed into any pane. It is a tracker write on the user's key, like an answer. In tree mode (`T`) each
  decision nests under its task's row, which nests under the task's ancestors (see "Tree mode").
  **The count is the rows.** One definition (`App::decision_count`) counts the decisions the
  list would show under the same scope and mine/everyone setting, split into open (waiting on
  you) and answered (waiting on the orchestrator), and the tab, the list title and the context
  picker all use it. With none answered it is a plain number; otherwise the tab reads
  `d Decisions (0 +1 answered)` and the list title and picker `0 open · 1 answered`. A count
  never disagrees with the rows below it: an answer can be a reply about something else, so an
  answered decision is not proof you no longer owe one, and hiding it from the count hid exactly
  that case.
- **Sessions.** ccmon parity: status, repo, branch, tool, age and calls, now with the task each
  session belongs to, grouped by context like the other lists. Keys as in ccmon: jump, quick reply, send prompt, log view, describe, close,
  reopen, snapshot and restore. Each row starts with an **index key**, tmux choose-tree style:
  rows 0–9 take the plain digit, rows 10–35 take `M-a`…`M-z` (Meta+letter); later rows get none.
  Pressing it acts on that row as `Enter` would (jump; reopen, confirmed, in the closed list).
  Indices follow the displayed order (grouping, filter), so they are recomputed on every reload.
- **Transcript viewer.** Renders a Claude Code `.jsonl` as user and assistant turns, with tool calls
  collapsed to one line (expand on Enter), and searching with `/`.
- **Selection is by item, not by row.** The task, decision and session lists keep their cursor on
  the same item across reloads, re-sorts, folds and session changes, wherever it moves. Every
  row has a stable key (`task:<ctx>/<id>`, `decision:<ctx>/<task>/<key>`, and in tree mode
  `node:<ctx>/<id>`). When the selected item goes into a fold, the cursor goes to the folded row
  that hides it. When it leaves the list (a decision was answered, say), the cursor stays on the
  same row, clamped to the list's new length.
- **Tree mode** (`T` on Tasks or Decisions). Each of the two lists switches between flat (the
  default, as above) and a tree, independently, for the life of the process (not saved, like the
  sort). The list title says so: `Tasks · all contexts · tree`, plus `· N folded` while N of the
  rows shown are folded.
  - **Shape.** Inside each context's block (all-contexts mode keeps its headings; one-context
    mode has none), rows nest under their ancestors to any depth, from each task's
    `tracker.ancestors`, with box-drawing guides (`├─ `, `└─ `, `│  `, `   `). A row with
    children carries a fold marker before its id: `▾` unfolded, `▸` folded.
  - **Node rows.** An ancestor that is not itself in the list (an epic has no task file of its
    own, or its task is filtered out or not yours) becomes a node row built from the tasks'
    ancestor data: id, title in bold (`(not read)` when baton could not read it), its type in the
    state column (dim, e.g. `epic`), and a roll-up after the title of what is under it:
    `· 3 tasks · 1 needs you`, the needs-you part in the alert colour and left out at 0. A task
    row with children shows the same roll-up while folded, counting what is below it. So a fold
    never hides that something needs you.
  - **An ancestor that is in the list** is that task's own row, with its children under it. A
    task's own `ancestors` decide where it sits; for a node only other tasks name, the first
    chain (in list order) that names it decides. Chains that loop are cut where the loop closes.
  - **Order.** Siblings keep the view's current order (the default tiered order, or an `S`
    column sort): a subtree ranks at the position of its earliest member in that order, so a
    stream with a task that needs you floats up with it. Tasks with no parent sit at the top
    level among the subtrees, ranked the same way.
  - **What is in it.** The scope, mine/everyone and the `/` filter apply to the tasks first;
    nodes are derived from what remains. A filter shows the matching tasks plus the node rows
    needed to place them. Heading counts are the context's tasks, folded or not.
  - **Keys.** Node rows are selectable. `space` folds or unfolds the row under the cursor (a node,
    or a task with children); `Enter` on a node row does the same (a node has no detail); `z`
    folds every node of the list, `Z` unfolds them all. On a node row the task keys (`o` `e` `p`
    `c` `w` `W` `*` `+`, `:`/`i`, `a`, `Q`, `1`–`9`) do nothing: there is no task under the cursor.
    Folds are kept per list, keyed by context and id, for the life of the process (not saved);
    switching to flat and back keeps them.
  - **Decisions.** Each decision nests under a node row for its task (id and title), which nests
    under the task's ancestors. Task and ancestor rows are node rows here (foldable, selectable,
    nothing beside them but their roll-up and the fold keys). Roll-ups count `· N open · M
    answered` (the answered part only when there are any). Decision rows keep their flat
    rendering and keys.
  - **Wide layout.** The left column shows the same tree rows. Moving the cursor onto a node row
    leaves the detail on the task it last showed; `space` folds there too while the list has
    focus.
- **Sorting lists** (`S` on Tasks, Decisions or Sessions). `S` highlights each sortable column's
  letter in the header: its first letter, unless an earlier column's first letter is the same, else
  the first of its later letters still free. First letters are handed out before any fallback, so a
  fallback never takes another column's first letter (Tasks: `s`tate, `t`ask, t`i`tle, ti`c`ket,
  `P`R, `l`ist, `a`ge; Sessions: `s`tatus, `t`mux, `w`orktree, `b`ranch, tas`k`, `d`escription,
  `a`ge, `c`alls). The next key picks: a
  letter sorts by that column ascending, the same letter again flips it, `S` goes back to the
  default order, and anything else cancels. Decisions has no header row, so while `S` waits its
  title lists the fields with the letter bracketed (`[t]ask [q]uestion [s]tate [a]ge`).
  - A column sort **replaces** the default tiered order outright; the title says `by age ▲` and
    the header marks the column, so a sorted list is never mistaken for the default. Ties keep
    their default order (the sort is stable), and missing values sort last in either direction.
  - Age ascending is newest first, as the column reads. State sorts by badge urgency, a session's
    status by needs-you, working, idle, closed.
  - In all-contexts mode the sort applies within each context's block; the blocks stay.
  - Each list keeps its own sort for the life of the process (not saved). The Decisions sort is
    its own: sorting Tasks leaves Decisions in default task order.
  - The cursor stays on its item across a re-sort, and Sessions' index keys follow the sorted
    order, as they follow any displayed order.
- **Filtering lists** (`/` on Tasks, Decisions or Sessions), k9s-style. `/` opens a filter
  prompt in the footer and the list narrows as you type. Enter locks the view with that filter;
  Esc while typing clears it and shows the whole list again; Esc on a locked filtered view does
  the same (a second Esc then goes back as usual). See "Filtering" under "As built".
- **Wide layout.** On a terminal at least 140 columns wide, Enter on a task or decision keeps
  the list it came from as a left column and shows the detail beside it; moving the list
  selection moves the detail with it. Narrower, the detail replaces the list. See "Layout and
  colour" under "As built". A filtered list stays filtered in that left column.
- **Input bar** (`:` or `i` from any view). Sends an instruction or answer to the selected task (see
  "Routing input").

## Per-context adapters

The core never interprets ticket systems. Each context **may** provide an adapter file in its
workspace repo, `<workspace>/fermata.yaml`, next to its `guidance.md`. A context with no file gets no
ticket or epic panel; everything else still works.

```yaml
# <workspace>/fermata.yaml
ticket:
  key_from: label                         # "label": the first label matching `pattern`;
                                          # "remote": `pattern` on the task's external ref (its own
                                          # or inherited, baton's `tracker.remote.ref`), else labels
  pattern: '^jira-([A-Z]+-[0-9]+)$'       # capture group 1 is the key
  url: 'https://example.atlassian.net/browse/{key}'
  info: ['./fermata/ticket-info.sh', '{key}']   # run from the workspace dir; prints TicketInfo JSON
  ttl: 300                                # seconds to cache info output
  timeout: 5                              # seconds `info` may run (default 5, clamped to 1–30)
progress:
  status: '~/notes/tickets/{key}/STATUS.md'      # first line = one-line status
  checklist: '~/notes/tickets/{key}/tasks.md'    # counts "- [x]" vs "- [ ]"
pr:
  provider: github                        # unused: the context's integration.forge picks the forge
priorities:                               # pinned streams, top first; editable from fermata
  - epic: ABC-100
  - ticket: ABC-123
```

### TicketInfo contract (what `info` prints)

```json
{
  "key": "ABC-110",
  "title": "Billing: retry failed invoice exports",
  "status": "In Progress",
  "assignee": "…",
  "url": "https://…/browse/ABC-110",
  "epic": { "key": "ABC-100", "title": "…", "url": "https://…/browse/ABC-100" },
  "ancestors": [ { "key": "ABC-100", "title": "…", "type": "epic", "url": "https://…/browse/ABC-100" } ],
  "extra_links": [ { "label": "Design doc", "url": "https://…" } ]
}
```

- Every field except `key` is optional. Unknown fields are ignored.
- `ancestors` is the ticket's chain in its own tracker, nearest first (story, epic, …), shown as
  the detail's `remote` trail. An entry without `url` gets the `url` template's. `epic` stays: it
  is what `e` opens and what an `epic:` pin matches.
- Output is cached per key for `ttl`; `r` in the detail view forces a refresh. A failure keeps
  the last good output on screen, marked stale (see "Failures, staleness and logging").
- The adapter script is owned by the context. In a JIRA-backed context it is the only code that touches the
  `jira` CLI or the ticket notes directory.

### When `info` fails

An adapter that cannot produce TicketInfo says why by printing an **error object** on stdout
instead:

```json
{ "error": { "kind": "unavailable", "message": "jira: request timed out" } }
```

| `kind` | means | panel label |
|---|---|---|
| `not_found` | the source answered and has no such ticket | `ticket not found` |
| `unavailable` | transient: network, VPN, expired auth, the source timed out. Worth retrying later | `ticket source unavailable` |
| `error` | anything else, misconfiguration included | `adapter error` |

- `kind` is the only field fermata acts on. A missing or unrecognised `kind` reads as `error`.
  `message` is optional, should be one line, and is shown after the label, truncated.
- An error object wins over the exit status, so an adapter may print one and exit non-zero.
- What fermata does on its own, for adapters that never print an error object (backward
  compatible with every adapter written before this contract):
  - a non-zero exit, or stdout that is not valid JSON: `adapter error`, with the first line of
    stderr as the message;
  - the adapter outliving its `timeout`: fermata kills it and shows `adapter timed out after Ns`.
- In every case the panel still shows the key and the `url` template, or the last good
  TicketInfo marked stale when there was one. One log line records the outcome with the context,
  exit status and a stderr summary; repeats of the same failure are collapsed. The UI never
  blocks.
- `--dump` carries the result as `ticket_error: {"kind", "message"}`, with `kind` one of
  `not_found`, `unavailable`, `timeout` or `error` (`timeout_secs` too for a timeout).
- A failure is cached for less than `ttl`: `not_found` for half of it, the others for a tenth
  (at least 15 s), each doubling on repeats up to `ttl`. Failures are kept on disk too, so a
  restart does not retry every failing key at once. `r` retries at once.
- Why an error object and not exit codes: shells exit 2 on a syntax or usage error, so "exit 2 =
  not found" would turn a broken script into "ticket not found", the very misreading this
  contract exists to stop.

Conventions for adapter authors:

- **Pass the underlying tool's error text through to stderr.** fermata logs it; swallowing it
  and printing "no result" reads as "the ticket doesn't exist" when the real cause was a timeout
  or an expired login.
- **Finish within budget.** fermata exports `FERMATA_INFO_TIMEOUT` (whole seconds) to the
  adapter. Bound your own calls below it, so the adapter's reason (`unavailable: … timed out`)
  reaches the panel rather than fermata's bare kill.
- Don't assume a local layout exists: a fallback that reads files must treat a missing file as
  "no data", not as an error, and never as `not_found` unless the source of truth said so.

`examples/ticket-info.sh` is a portable example (POSIX `sh`, no GNU `timeout`) that follows all
three, using GitHub issues via `gh` as the ticket source. Copy it into a workspace and replace the
lookup.

`priorities` entries match a task when its ticket key equals `ticket`, or its ticket's epic key
equals `epic`. Editing priorities from fermata rewrites only the `priorities` block.

## Routing input

When you type an answer or an instruction for a task:

1. **The task has a live interactive session** (a session on the task in baton's state
   directory): send it to that pane with `tmux send-keys`.
2. **Its agent was launched and hasn't started** (a launch record and no live session of its
   own; see "Launches"): **ask**, never route silently. Nothing is ever typed into that pane: an
   agent at Claude Code's folder-trust prompt would take the keys, and Enter picks "No, exit".
   The prompt is `<task>: session not started (<state>) — open the pane, or send to the home
   session (<pane>)?`; `o` opens the pane (nothing is sent or noted), and only a yes sends it to
   the orchestrator, as in 3 (with no orchestrator, a yes keeps the note only). A yes covers that
   launch in that state and that home pane: if either changes, it asks again. Over the API it is
   a `needs_confirm` whose error carries the launch's `pane`.
3. **Otherwise** (background worker, or no session): send it to the **orchestrator's** pane,
   prefixed `[fermata <task-id>]`. The orchestrator relays it to the worker or acts on it, which
   keeps every approval gate in one place. The orchestrator is the context's live home session
   whose directory is the context's workspace directory.
4. **Always**, once it is routed, record it in the tracker through `frontend.sh`, so history is
   complete (input still waiting on a yes, or cancelled, records nothing):
   - **On a decision with an id** (the selected row in Decisions, else the task's only open
     one): `frontend.sh reply <id> <decision> --kind answer|question --text … --by user --via fermata`.
     It is a **question** when the text ends in `?` or was typed after `Q`; a question keeps
     the decision open (and needing you) until the orchestrator responds. An answer marks it
     answered; the orchestrator resolves it once it has acted. The payload is
     `[fermata <task> <decision> <kind>] text` on **every** route, the task's own session as
     well as the orchestrator, so the receiver always knows which decision and what kind: a
     session with several questions queued could not otherwise tell which one an answer is for.
     Free input that replies to no decision goes to a session as typed.
   - **Otherwise** (plain instructions, a session waiting at its input line, or a legacy note
     decision):
     `frontend.sh note <id> --text "ANSWER (fermata, <ts>, <outcome>, re <key>): …"`; `<outcome>` is what
     routing did (`delivered to a:1.1`, `queued for o:1.2`, `held for a:1.1`, `note only`,
     `send failed to a:1.1`), and `re` names the one legacy decision it answers, or `none` (see
     "Legacy decisions"). Input that names no decision answers the task's only open one, if that
     is a legacy one. An answer to a legacy decision has ` (re: <the question's start>)` added,
     in the pane and in the note, since its payload carries no decision id. Notes never touch a
     decision with an id, so free text can never hide one.

If no orchestrator session is found, fermata says so and keeps the note only. The orchestrator picks
it up on its next sweep.

Whenever input does not reach the task's own session, the reply says so on the status line, not
only in the note: `no session of its own; to the orchestrator; sent to o:1.2 …`, `session not
started; to the home session instead; …`, or the reason it is a note only. The input line names the
route before you type (`→ orchestrator o:1.2 (no session of its own)`, `→ session not started
a:1.2; asks first`).

Never send keys to a pane that does not run Claude Code unless the user confirms: a shell would run
the text, and a busy program's own output would interleave with it. Claude Code takes input at any
time, and queues what is typed while it works.

Never type into a Claude Code pane that has a dialog open (AskUserQuestion, a permission prompt,
plan approval): the keystrokes answer the dialog. The answer is **held** and sent when the dialog
closes, unless the pane no longer runs Claude Code by then. A quick reply, which may be meant for the
dialog, asks instead. Every routed answer keeps a record of what became of it; see "Answer delivery".

Panes are found by process, never by ccmon's recorded `tmux_target` alone. ccmon records that
address once, at SessionStart, and pane indexes shift as panes are opened and closed: a recorded
`ccmon:1.2` can come to name an unrelated shell, which once received a routed answer as a command.
See "Pane resolution" under "As built".

## Linking things to a task

- **Worktree → task:** the identity carrier at `$(git -C <wt> rev-parse --git-dir)/baton-identity`
  (`leaf=`, `kind=`, `pr=`), read-only.
- **Task → worktree, branches, PR:** the task file. Its `worktree` is the task's local worktree,
  and `branches.items[]` is the branch registry as baton last read it, each entry with the
  `change` (the PR) baton read from the forge. Registry entries come first; the local worktree is
  added as an `open` branch when no entry names it.
- **Session → task:** the session file's `leaf`, else its directory (`launch_dir`) matched
  against task worktrees.
- **Background worker → task:** the `worker-start` event's `description` names the task id
  (a convention the orchestrator follows: `"ctx-01z: review #4602"`), or the worker was started
  from a session on the task (see "Workers" below). Its `worker-stop` event carries its report.
- **Session → transcript:** the session file's optional `transcript` pointer, when its `format`
  is one fermata reads (`claude-code-jsonl`). A Claude Code worker's transcript is beside it,
  at `<transcript without .jsonl>/subagents/agent-<worker id>.jsonl`.

## Workflow conventions this relies on

These go into the context's `guidance.md` and worker brief, not into fermata:

- A worker's Agent `description` starts with its task id.
- A worker, or the sweep, updates the context's status file for the task (for example `STATUS.md`).
- Decisions are posed with `tracker.sh ask` (question, options, recommendation) and closed
  with `tracker.sh resolve` once acted on; `reply --kind response` answers a user's question.
  The verbs keep the `needs-decision` label in step. A `DECISION (…)` note with the label is
  the legacy form and is still read; so are `DECISION` notes left as the task's last notes
  without the label, marked "label missing", so a slipped label stays visible.

One convention ships with baton rather than with each context: the orchestrator heads the part of
a reply that is about a task with `### <task-id>` (baton `references/orchestrator-replies.md`,
injected by baton's SessionStart hook). The Conversation view is built on it.

## Client and server

fermata splits into an **engine** that owns the data and the actions, and **clients** that show the
data and ask for the actions. The TUI is one client. The HTTP server is how any other client, such as
a web page, reaches the same engine.

### Layers

| Layer | File | Owns | Must not |
|---|---|---|---|
| Interface | `api.rs` | the `Api` trait, every request, reply, event and error type | know about tmux, HTTP or ratatui |
| Projection | `project.rs` | the engine's data as API types: the one place that decides what clients see | do I/O |
| Engine | `engine.rs` | `Loader`, `Router`, `Actions`, `Store`, file watching, reload debounce, the sweep, held-answer release, receipt checks; implements `Api` | hold a cursor, filter or scope |
| HTTP | `server.rs` | maps HTTP to `Api`, authentication, the event stream | hold any logic of its own |
| TUI | `app.rs`, `ui.rs` | views, cursors, filters, scope, input, viewer; holds an `Arc<dyn Api>` | reach `Loader`, `Router`, `Actions` or the tracker |
| Desk | `desk.rs` | what the TUI does on the viewer's own machine: tmux client, browser | be part of the API |

`Api` is the seam: `state`, `query(Query)`, `command(Command)`, `subscribe`. The TUI gets an
in-process `Engine`. An HTTP client implementing the same trait can be added later without changing
the TUI. A test fails if `app.rs` or `ui.rs` names an engine-side module, so the TUI stays an
ordinary client.

### Processes

- `fermata` runs the TUI on its own in-process engine, as today. Nothing listens.
- `fermata --serve` runs the TUI and also serves that engine.
- `fermata serve` serves with no terminal. `--port` (default 7878), `--read-only`, `--dry-run` and
  `--allow-origin` apply to both serving forms. `--read-only` limits HTTP clients only: under
  `fermata --serve` the TUI still sends.
- The TUI's header shows `serving`, or `⚠ not serving · H`; Health has the URL or the reason.
- **One server per data directory**, held by a lock on `server.lock`. With one already running,
  `fermata serve` exits 1 and names it, and `fermata --serve` carries on as a plain TUI and says so.
- A TUI and a server may run together, as two TUIs may today. Held-answer release and the sweep
  already re-check under the store lock, so neither happens twice; they only cost a duplicate read.
- The running server writes `server.json` (address, pid, version, instance id) to the data
  directory (mode 0600), for local clients to find it. It removes it on exit, also on SIGINT, SIGTERM
  and SIGHUP. SIGKILL or a crash leaves it behind, and another user's program may then take the port,
  so a client checks that the pid is alive before it sends the token there.

### Reads

All under `/v1`, all JSON, all from the engine's own state: a read never waits on a tracker, the forge or
an adapter unless the table says so.

| Verb | Returns |
|---|---|
| `GET /server` | fermata version and commit, API version, instance id, dry-run, read-only, uptime |
| `GET /state` | the whole dashboard: contexts, tasks (with decisions), sessions, deliveries, source health, errors; see "The state document" |
| `GET /tasks/{context}/{id}` | one task, its deliveries, and the **route** an answer would take now (`session`, `orchestrator`, `note`, or `launch`: its agent hasn't started, so it asks; pane label; whether a dialog is open) |
| `GET /tasks/{context}/{id}/timeline` | the timeline (reads files) |
| `GET /tasks/{context}/{id}/conversation` | the conversation (reads files) |
| `GET /sessions?closed=true` | archived sessions |
| `GET /sessions/{id}/log` | the session's log |
| `GET /sessions/{id}/pane` | its pane now (id and label), or why it cannot be found |
| `GET /transcripts/{ref}` | the transcript's tail, parsed; `?around=<ts>` centres it |
| `GET /events` | the event stream |

Task routes carry the context because ids are unique only within a tracker.

### The state document

One document for every scope. **Scope, filters and mine/everyone are the client's choice**, so two
clients can look at different contexts through one server. What each client would otherwise have to
work out again, the engine computes:

- `contexts`: registry order, each with `me` (null when unknown), counts (shown, mine, needs you,
  open decisions, state unknown, backlog) and whether its task list is stale. Then one
  with an empty name, for sessions belonging to no context.
- Each task: `context`, `mine`, `needs_you`, `rank` (its place in the engine's order within its
  context), `decisions`, `session_id`, `pins`.
- `decisions`: the Decisions view's rows in order, as references to (context, task, decision).
- `phase`: `empty`, `preview` (cache only) or `loaded`. A client must be able to tell "nothing in
  flight" from "not read yet", and every stale or failed source keeps its own marker, as in the TUI.
- `notices`: the last 20 things the engine did or noticed on its own (a released answer, a failed
  reload), numbered, so each client can show each one once.
- `instance` and `rev`. `rev` rises by one per change within an instance. `ETag` is
  `"<instance>-<rev>"`; `If-None-Match` answers 304, so a client may simply poll.

The API has its own types rather than serializing internal structs, so an internal rename cannot
change the contract, and adapter commands and tracker locations are never sent. A golden JSON fixture
pins the shape. Within `/v1`, fields are only ever added and clients ignore what they do not know.

### Events

`GET /events` is a server-sent event stream that says **what changed, never the change itself**:
`{"instance": …, "rev": 41, "sections": ["tasks", "deliveries"]}`. The client then re-reads. A lost or
merged event therefore cannot leave a client wrong. A new connection gets one event at once, and an
instance change means a restart: re-read everything. Keepalive every 15 s.

### Commands

`POST`, JSON body, reply `{"summary": …}` plus what the verb names.

| Verb | Body | Note |
|---|---|---|
| `/refresh` | `force`, optional `context` + `task` | one task, or everything |
| `/tasks/{context}/{id}/answer` | `text`, optional `decision`, `ask` | routed as "Routing input"; returns the delivery |
| `/deliveries/{id}/resend` | | no second note, as today |
| `/tasks/{context}/{id}/pin` | `target` (`ticket` or `epic`), `pinned` | sets, does not toggle |
| `/sessions/{id}/send` | `text` | quick reply, no task |
| `/sessions/{id}/describe` | `text` | |
| `/sessions/{id}/close`, `/reopen` | | confirms |
| `/snapshots` | | save |
| `/snapshots/restore` | | restores the latest; confirms |

These are the actions the TUI already has. Serving adds **no new outward action**: nothing pushes,
merges, comments or transitions a ticket.

**Confirmation.** A command that needs a yes answers 409 `needs_confirm` with a prompt to show and a
`confirm` token. The client asks the user and repeats the command with the token. The token is
derived from the whole command (so a yes to one text is none to another) and from what it acts on
(the pane and its status, the session, the snapshot's contents), so if that has changed meanwhile the
repeat gets a fresh 409. Only a yes to closing a session with its pane also covers keeping the pane.
Restore runs the very snapshot it asked about. The TUI's own confirmations use it too.

**Retries.** Every command takes an optional `request_id`. A repeat of one seen in the last 10
minutes (of the latest 256) returns the first result instead of typing the text again. It is kept in
memory, so a retry across a server restart can repeat.

**Stale answers.** An answer to a decision the engine no longer lists as unresolved is refused with
409 `gone`, so a page left open cannot answer a settled question. A resend of one is too, and only
the latest of a task's answers that did not arrive can be resent.

**Errors** are `{"error": {"code", "message"}}`: 400 `bad_request`, 401 `unauthorized`, 403
`forbidden` (origin, host) or `read_only`, 404 `not_found`, 409 `needs_confirm` or `gone`, 502
`source_failed`.

### What stays on the client's machine

Opening a URL, jumping to a pane, opening a tmux window in a worktree and copying text act on *the
viewer's* screen, so no verb does them. The API returns the URLs, the pane and the worktree, and the
TUI acts on them itself when it runs beside the panes. A web page opens the URLs and leaves out jump.

### Safety

This API can type into terminals running an agent, so reaching it is close to having a shell.

- It listens on 127.0.0.1 only. There is no flag to bind wider, and no way to allow another `Host`.
- Every request needs `Authorization: Bearer <token>`, including reads, since transcripts can hold
  secrets. The token is random, made on first serve, in `server.token` (mode 0600). It is never
  accepted in a URL and never logged.
- Requests whose `Host` is not `127.0.0.1` are refused (DNS rebinding). `localhost` is too: it may
  resolve to `::1`, where another user's program could listen on the same port. Those carrying an
  `Origin` that is not allowed are refused, and there are no CORS headers by default;
  `--allow-origin` names exact origins, with no wildcard.
- Commands require `Content-Type: application/json`. Bodies are capped at 64 KB, and a field the
  command does not know is refused.
- A request has 10 s for its head and 10 s for its body, and at most 64 connections are served at a
  time, so a stalled client cannot use up the process's file descriptors.
- Text with a control character or newline is refused, because it would press keys in the pane, and
  it reaches tmux after `--`, so text starting with `-` is not read as flags.
- **No path ever comes from a client.** Transcripts are named by an opaque reference the server
  issued, resolved again on use, and refused unless, after symlinks are followed, it is a `.jsonl`
  that a session in baton's state directory points to as its transcript, or a worker's transcript
  in the `subagents/` directory beside one. Session and delivery ids pass `valid_id`.
- `--read-only` refuses every command except `refresh`.
- Each command is logged with its verb and target, not its text, also when its client hangs up. The
  log is readable by its owner only (0600). Under `--dry-run` it does hold the text: it is the record
  of what would have been typed.

### Choices and why

| Choice | Instead of | Because |
|---|---|---|
| HTTP + JSON + SSE | gRPC, WebSocket, a Unix socket | a browser can use it with no library; traffic is one-way except commands |
| `axum` | a hand-written server | tokio is already here; SSE, routing and limits come tested |
| Invalidation events | pushed deltas | no merge logic in each client, and a lost event is harmless |
| Own engine per TUI | TUI always attaches to a daemon | the dashboard must work with nothing else running |
| A static token | accounts | one user, one machine |

Not in this work: a web frontend, remote binding, several users, TUI over HTTP (`--connect`).

### Build order

1. **Engine extraction.** `api.rs`, `engine.rs`; the TUI moves onto `Arc<dyn Api>`. No visible change.
2. **Server.** `server.rs`, `serve` / `--serve`, safety, golden fixture, and `API.md` with the full
   field reference and a worked client example using only `curl`.

## Data refresh

- **Everything is a file.** fermata watches baton's state directory (FSEvents on macOS, via the
  `notify` crate) and re-reads what changed: a session file or event log re-reads the sessions;
  a task file or `context.json` re-reads the tasks (debounced to one per second). It never polls
  the tracker or the forge, and never on a timer.
- **Asking baton to read again.** `R` runs `frontend.sh refresh` for every context, and `r` in a
  detail runs `frontend.sh refresh --task <id>`, in the background: what baton finds arrives as
  its files change. baton throttles refreshes; a throttled request says when the next is
  allowed. fermata re-reads the files at once either way.
- **Ages.** Every part baton writes carries the time it read it (`observed_at`). The header shows
  how old the tasks in scope are (`tasks read 3m ago`, `⚠` past 15 minutes, `tasks not read yet`
  when baton never read a context), and the detail view a `read` line for the task, its
  decisions, its branches, its PR and its review.
- **Ticket info:** adapter `ttl`, with the failure rules under "Failures, staleness and logging".
- **Cost.** A refresh re-reads only the files that changed (see "Workers" under "Data"). The TUI
  draws after a key, a message or a new state, and otherwise once a second for the ages on screen.
- Logging: warnings and errors, plus one info line per answer delivery, size-capped. Never log per redraw, and collapse
  a repeated failure into one line rather than one per key per retry.

## Tech

- Rust (stable). `ratatui` + `crossterm` (resize and mouse), `tokio` for subprocess fan-out,
  `notify` for file watching, `serde`/`serde_json`/`serde_yaml`, `open` for the browser.
- All external access is through baton's `frontend.sh`, `tmux` and adapter commands; tracker and
  forge data come from baton's state files. No direct API clients or tokens.
- Every external command runs under one deadline that covers its output as well as its exit. It
  gets its own process group; at the deadline fermata kills the whole group and stops waiting on
  its pipes, so a forked descendant still holding stdout (say, one stuck on a lock) cannot keep a
  source waiting past its timeout. A descendant that has released the pipes is left alone.

## Milestones

0. **Spike.**
   - Confirm the subagent transcript layout and the `description` → task convention (layout
     confirmed 2026-11-12).
   - Test routing input to a pane against a scratch tmux session, never a live one.
   - Install the Rust toolchain and scaffold the crate.
1. **Read-only core.** Contexts, tasks, links, detail panel, open-in-browser, priority sort, the
   first per-context adapter (`fermata.yaml` + `ticket-info.sh`).
2. **Decisions and input.** Decision view, answering, input bar, routing, notes.
3. **History.** Timeline and transcript viewer.
4. **ccmon parity.** Sessions view with ccmon's actions. Fix ccmon's notification hook (reads nested
   keys; Claude Code sends top-level `message` / `notification_type`) and record
   `transcript_path`. Then retire `dashboard.py`. (Done by porting the hooks into fermata, and
   since replaced by baton's state directory; see "Sessions: the baton state directory".)

## As built (2026-11-12)

Refinements made while building M1–M4. These are the current behaviour.

### Modes and keys

- `fermata` runs the TUI; `--dry-run` logs input instead of sending keys or writing notes, and
  turns `w`, session jump and every session action into logged no-ops (and skips the sweep) (read-only probes such as
  `ps` and `tmux has-session` still run so the preview is accurate). `--context <name>` starts in
  one-context mode on that context. `--dump [--task <id>]` prints the joined task list, or one
  task plus its timeline and conversation, as JSON; `--dump-sessions` prints the live sessions.
  `fermata hook <event>` is a retired no-op (see "Sessions: the baton state directory").
  `fermata goto` jumps to the running fermata (see "Jumping to fermata"); `fermata cleanup
  [--dry-run]` and `fermata snapshot save|restore|list` run the sweep and the snapshot actions
  once (see "Sessions: the baton state directory" and "Session actions").
  `--version`/`-V` prints `fermata <version> (<commit>, built <time>)` and exits (see "Build identity").
  `--doctor` loads once, prints the health report (see "Health") and exits 1 when any source
  is degraded.
- Global: `t` tasks, `d` decisions, `s` sessions, `H` health (all four from any view but the viewer), `?` help, `R` full reload (re-resolves contexts,
  bypasses caches), `Esc`/`q` back, `q` on a top view quits, `m` toggles mouse capture. Mouse
  capture is **off** by default so terminal text selection works; the footer shows its state.
- Tasks, Decisions and Sessions: `/` filters the list (see "Filtering").
- Tasks and Decisions: `T` flat ↔ tree, `space` fold/unfold the row under the cursor (and
  `Enter` on a node row), `z` fold all, `Z` unfold all (see "Tree mode" under "Views").
- Tasks, Detail, Decisions and Sessions: `M` mode, `C` context picker, `[`/`]` previous/next
  context (see "Information architecture").
- Tasks and Detail: `u` mine ↔ everyone (see "Mine or everyone").
- Tasks and detail: `o` `e` `p` `c` `w` as above, `:`/`i` input bar, `*` pin/unpin the ticket,
  `+` pin/unpin the epic, `r` refresh (tasks: ask baton to refresh every context and reload; detail: ask baton to
  refresh that task, re-read its file and bypass the ticket cache).
- Detail: `v` opens the Conversation.
- Wide detail (140+ columns): `j`/`k`/`g`/`G` move the list column and the detail follows;
  `space` folds there while the list has focus; `Tab` or Enter focuses the timeline, `Tab` the
  list again. See "Layout and colour".
- Decisions and detail: `1`–`9` **pre-fill** `Option N: <text>` into the input bar instead of
  sending immediately, so a stray key never answers a decision. On a decision with no options
  (its choices only in its text) the digit pre-fills itself as the answer. `a` free-form; `Q` the same,
  but recorded as a question. Decisions: `U` reopens an answered decision (see "Views"). `Enter` on a decision that is open as a prompt in a pane jumps to
  that pane; on any other it opens the task's detail. A dialog that is not a decision in the
  tracker (a permission prompt, a plan approval) can only be answered in its pane, so there the
  answer keys say so.
- Sessions: `Enter` jump (`tmux switch-client`), `r` quick reply to that pane, `l` session log,
  `v` session transcript, `o` the session's task, `e` describe, `x` close, `X` toggle the closed
  list (where `Enter` reopens and `e` edits the record's description), `B` save a snapshot (backup), `L`
  restore the latest snapshot. Close, reopen and restore always ask first (see "Session actions").
  `0`–`9` and `M-a`…`M-z` act on the row showing that index key, as `Enter` would. Digits mean
  this only in Sessions; Decisions and detail keep them for options. `M-` needs the terminal to
  send Option/Alt as Meta (iTerm2: Profiles → Keys → "Esc+"; Terminal.app: "Use Option as Meta
  key"); otherwise Option+letter types a character and the key does nothing. In Sessions a Meta
  letter is never a global key, so `M-d`, `M-s`, `M-t` pick rows rather than switching views.
- Viewer: `j/k`, `Space`/`b` page, `g`/`G`, `Enter` expand/collapse a tool call or result, `/`
  search (matches inside collapsed tool bodies land on the tool line), `n`/`N`, `t` the
  transcript behind the entry (`Esc` comes back to where it was opened from).

### Filtering

- Each of the three lists keeps its own filter, so switching views keeps them; the closed and
  live session lists share the Sessions one.
- A row matches when every space-separated word of the filter appears in it, ignoring case.
  The text searched is what the row shows: tasks match on id, state, title (with its waiting
  text), ticket key and context (so in all-contexts mode a context's name narrows to its block); decisions on task id, title and decision text; sessions on status, recorded tmux
  address, worktree, branch, task id and description.
- While typing, every key goes to the prompt (so `t`, `q` and the rest type themselves).
  Backspace deletes, Ctrl-U clears, Up/Down move the cursor in the narrowed list. `/` on a
  locked filter reopens the prompt with the filter in it, to refine it.
- Locking an empty filter is the same as clearing it.
- The cursor stays on its item while the filter narrows, if the item still matches; otherwise
  it goes to the first row. Selection-by-item (above) applies to the narrowed list.
- The list's title shows the scope, `shown/total` and the filter, so neither a locked filter
  nor one-context mode is ever invisible. Header counts (decisions, sessions, "need you") are
  the scope's totals, never narrowed by a filter.

### Data

- **Locating baton** follows baton's own rule: `$CLAUDE_PLUGIN_ROOT` → the locate pointer
  `${XDG_CONFIG_HOME:-~/.config}/baton/root` → `installed_plugins.json` (user scope first) → newest
  `cache/maestro/baton/*` by version, then `~/code/maestro/baton` over whichever answered unless its
  `.claude-plugin/plugin.json` version is older (a clone behind `main` would run an older baton).
- **Contexts** are the registry's workspaces (their `context.yaml` gives the name, `home` and
  member repos; `fermata.yaml` the adapter), together with every context baton's state directory
  holds.
- **baton's frontend interface.** fermata asks `frontend.sh version` once per baton (and again on
  `R`) and needs interface 1; another number, or no baton, is an error line and a degraded `baton
  frontend` health row, while the files are still shown. Every other verb (`refresh`, `note`,
  `reply`, `decide`, `resolve`, `resume-argv`) goes through `baton::call`, which
  refuses with that same message until the cached answer is interface 1; a `version` call that
  failed outright is not cached, so the next call asks again.
- **Notes** arrive as one text blob. An entry starts at a line shaped like `WORD (…):` or
  `WORD:`; other lines continue the previous entry. Stamps are usually date-only; in the timeline
  a date-only note sorts at the end of its day, capped at the task's `updated_at`. A hand-typed
  time-only stamp (`DECISION (14:02Z): …`) is kept but its date is unknown: the time column shows
  `?? 14:02Z` and the note sorts with the dated note before it in the blob (as the oldest when
  none is). Nothing guesses the date. New writes are clock-stamped by whoever writes them.
- **Decision options.** The orchestrator's format is parsed first:
  `DECISION (<ts>): <question> | 1) <option> | 2) <option> | … | Rec: <n or text>`. A numeric
  `Rec` is shown as `n) <option>`. Otherwise (the fallback): numbered or bulleted lines after the
  first, or inline `(1) … (2) …` markers, with a trailing `Rec:`/`Recommendation:`. A `needs-decision` task with
  no decision at all still shows a placeholder decision, so the label is never invisible.
- **Decisions** are the task file's `decisions.items[]`; resolved ones are dropped. Null
  (`decisions` not read yet) on a `needs-decision` task shows the placeholder decision.
- **Legacy decisions.** Every `DECISION` note with no `ANSWER` is waiting, each on its own row: one
  question, or the answer to one, never hides another. An `ANSWER` closes at most one:
  - with `re <key>` or `re <stamp>` in its head (`ANSWER (user, re 19:11Z): …`), the decision with
    that key, or with that stamp (or time of day) in its own head. It closes nothing if no open
    decision matches, or if several do; `re none` closes nothing.
  - with no `re`, the `DECISION` just before it, and only if no other `ANSWER` came between. A
    repeat of an answer therefore closes nothing more.

  The key is `n` and ten hex digits of a hash of the question's text. fermata writes it into its
  `ANSWER` notes, so the hash must never change. A question posted again word for word is one
  decision, waiting again. When in doubt a question stays visible. Notes are never matched against
  decisions with ids.
- **Unlabelled decisions (legacy).** On a task without `needs-decision`, the `DECISION` notes at the
  very end of its notes show as decisions too (needs you, in the Decisions view), headed
  "DECISION (label missing: no needs-decision)". Any other later note, `ANSWER` or not, takes them out:
  without the label there is nothing else to say they are still open. Decisions posed with
  `tracker.sh decide` carry the label by construction, so this applies only to legacy notes.
- **PR:** the `change` of the newest registry entry that has one: what baton last read from the
  forge for that entry's `pr_url` (or branch). A task with no such entry has no PR.
- **Checks.** The change's `checks.runs`, as baton copied them from the forge: one entry per check, its latest run, oldest first
  (baton's references/forge.md). Runs superseded on the same head, such as
  concurrency-cancelled duplicates, are left out by the forge. A run is failing, pending or
  passing as the forge says (on GitHub, failing is a latest run that concluded `FAILURE`,
  `ERROR`, `CANCELLED`, `TIMED_OUT`, `ACTION_REQUIRED` or `STARTUP_FAILURE`). `c` opens the
  first failing check, else the most recent one.
- **Which tasks load.** Every task file whose `tracker.status` is not `closed`. baton writes one
  for each active task and keeps the files of tasks with local work; a file whose `tracker` is
  null (baton has not read the tracker for it yet) is a row titled "(not read yet)". baton counts
  the stateless backlog it did not write files for (`context.json` `tasks.counts.backlog`):
  `· backlog N` on the context's heading, and in the header for the scope.
- **Declared state** (the task's `state`, written by `tracker.sh state`) is what a task says it
  is doing; the badges below are what fermata sees. The row shows both: the badge column holds
  the first match of the ladder, and when the task declared a state the title cell ends with it
  (`— waiting-on-review PR #12`, `— waiting on you: restart the router`, `— blocked on Security sign-off until 2026-12-01`,
  `— paused: user stopped the CI wait`). The detail view has a `state` line with who set it and
  when. A declared value fermata cannot read is shown as `state ?`, never as no state.
- **Badges** (first match): needs you (an open decision, your pending question
  included, though not an answered one; the live session is `needs_input` /
  `needs_permission`; or declared `waiting-on-me` or `waiting-on-action`. While the ball is held
  elsewhere (below), a session `needs_input` with no dialog open in its pane is only idle at its
  prompt and does not count; a dialog or a permission prompt still does) → **review requested** (see
  "Review waiting") → **review ?** (its state could not be read) → **overdue** (kept open and
  past its registry `until` date, see "Parked tasks"; or a declared `blocked` / `waiting-until`
  whose `until` has passed) → **CI failing** (open PR with a failing check) → **blocked**, when
  the ball is held elsewhere: the task file's `workflow` (baton's derivation, written by every
  refresh) has ball `external` (a declared `blocked`), `author` (a review whose author must act)
  or `dependency`, without `declared-stale`. It outranks an attached session, so a review waiting
  on its author reads `blocked · <on>`, or `waiting on <author>` with nothing declared → **state stale**
  (declared `waiting-on-review`, but its PR has merged, closed or been approved) → **stalled**
  (declared `working`, but no unfinished worker, no live session, and no change for 4 h) → ready
  to merge (open, not draft, APPROVED, no failing or pending checks) → waiting on CI (open with
  pending checks) → worker running (a matched worker with no `worker-stop` yet) → interactive (a live
  session) → the declared state itself: working, in review, blocked, waiting until, paused,
  done, cleanup → **parked** (`ready-for-worktree-delete` or `keep-task-open`) → **state unknown**
  (nothing above, and no state declared, or one fermata cannot read).
- **Never silently idle.** There is no "idle" badge. A shown task that declared nothing and has
  no world fact is **state unknown**, and the header counts them (`N state unknown`) for the
  scope. `paused` never ages into stalled: saying it is the point.
- **Change time for stalled.** "No change" uses the task's last change (tracker update,
  registry entries, session activity, worker transcripts) and the declared state's `at`,
  whichever is newest; with no readable time at all, a `working` task with nobody on it is
  stalled. baton's sweep check (`baton/references/sweep.md`) uses the same 4 h, but sees only the
  task and its declared state, not worker transcripts; change the two together.
- **Parked tasks.** A task is kept open when it carries `keep-task-open` or a registry entry says
  `keep_task_open: yes` (`baton:finish` writes both together, so the label is what decides that
  the registry is read). The newest registry entry that recorded `waiting_on` or `until` (written
  by `baton:finish`) says what it waits on. Parked and overdue rows show "waiting on X until D"
  after the title, and the detail view adds a `parked` line ("no reason recorded" when there is
  none). Overdue means `until` is before today's local date; due today is not overdue, and a date
  that is not `YYYY-MM-DD` never is.
- **Review waiting.** A task labelled `pr-review` (a review of somebody else's PR, from
  `baton:start --review`) carries baton's verdict in its file's `review`: `pending` is `yes`,
  `no` or `unknown`, with `why`. baton ranks it when it refreshes the state (`pr-review.sh
  rank`, the one place the rule lives); fermata only reads the part. `yes` is **review requested**, and the row shows the reason after the title; `unknown`
  (the PR could not be read) is **review ?**, never "not waiting", and sorts in the review group
  just below the confirmed ones. No `review` (not ranked yet) is neither.
- **Sort.** The groups (review waiting or unknown, needs-you pinned, needs-you, overdue, pinned, rest) come
  first. A waiting review is on top because somebody else is blocked on it, and it was an explicit
  instruction. Overdue sits just below needs-you because a missed look-again date is the next most
  urgent thing. Within a group the order is badge tier (needs you > review requested > review ? > overdue >
  CI failing > state stale > stalled > ready to merge > waiting on CI > working, meaning worker
  running, interactive or declared working > state unknown > in review > blocked > waiting
  until > paused > done, cleanup and parked), then pin order, then most recent change.
- **Workers:** each `worker-start` line in a state-directory event log is a worker, finished
  once a `worker-stop` with its `worker_id` follows; the stop's `report` is its report. The
  description `<task-id>:` is the convention, but a worker links when its description names the
  task id (or the task's ticket key, which workers launched before the convention used) anywhere
  as a whole word: `[XY] ctx-1v.2.8 resume and ship` links to `ctx-1v.2.8`, not to `ctx-1v.2` or
  `ctx-1v`. Not whole: preceded by a letter, digit, `-`, `_` or `.`; followed by one of those, or
  by `.` and more id (a sentence-ending `.` is fine). A worker also links, whatever its
  description, when it is in the task's own log (`events/<leaf>.jsonl`: started from a session
  on the task). Tasks find their workers through an index of the id-like pieces of each
  description, then apply the rules above. Workers come from the logs alone; fermata no longer
  scans an agent's subagent files.
- **Session transcripts:** the session file's `transcript.path` when its format is
  `claude-code-jsonl` and the file exists; nothing else.
- **Transcript viewer** streams line by line, reads at most the last 32 MB of a file, caps each
  text block at 20 KB and keeps at most 20,000 entries.

### Refresh

- A state-directory event names the file that changed. `tasks/` and `context.json` re-read the
  tasks (debounced to one per second); `sessions/` and `events/` re-read the snapshots and new
  event lines, re-match sessions to tasks and re-badge. Dot files (a writer's temporary file)
  are ignored; an event that names nothing, or the directory itself, re-reads both.
- `R` asks baton to refresh every context (`frontend.sh refresh`) and re-reads everything,
  bypassing the ticket cache. `r` on Tasks asks the same but keeps the cache. `r` in a detail asks
  baton to refresh that task, re-reads its file and bypasses the cache; opening a detail re-reads the file only.
- The header shows how old the tasks are (see "Data refresh").

### Caching and load time

- An on-disk cache lives at `~/Library/Caches/fermata/cache/` (or `$FERMATA_CACHE_DIR`), holding
  ticket info only, honouring the adapter `ttl` (`ticket2-*` entries, keyed by workspace and
  key). `R`, and `r` in a detail, bypass it. Tracker and forge data need no cache of
  fermata's: baton's files are it.
- A load reads every context's files (a few milliseconds each) and runs each task's adapter `info`
  side by side.
- **First paint.** On start the engine offers a view from the files and cached ticket info at
  once, with no adapter call, while the real load runs beside it; the header reads `loading…`
  until that lands. A real snapshot is never replaced by a preview.
- **A bad file.** A task file that cannot be read, or has a newer schema, is skipped and logged;
  the context's `task state` health row is degraded and names how many. The rest are shown.

### Build identity

- `build.rs` stamps the binary with the git commit it was built from (12 hex digits, plus
  `-dirty` when `fermata/` has uncommitted changes) and the build time in UTC. Outside a git
  checkout the commit reads `unknown`; `FERMATA_BUILD_COMMIT` overrides it, and
  `SOURCE_DATE_EPOCH` fixes the time for reproducible builds.
- `--version`, the Help title and the Health view all show it, so which source a running
  build came from, and how old it is, can be read off the screen.
- The build script re-runs when `HEAD`, the checked-out branch's ref, `src/`, `Cargo.toml`,
  `plugin.json` or the marketplace file changes, so the stamp tracks the source rather than the
  last `cargo clean`.
- The version `--version` prints is `Cargo.toml`'s, and fermata is also a plugin with its own
  version in `.claude-plugin/plugin.json` and the repo's `.claude-plugin/marketplace.json`.
  `build.rs` refuses to build when either of those (when present) differs from `Cargo.toml`, so
  the two cannot drift. **Bumping fermata** means changing all four together: `Cargo.toml`,
  `Cargo.lock` (`cargo build` rewrites it), `plugin.json` and the marketplace entry.

### Health

Every place fermata calls something external reports the outcome to one registry
(`health.rs`), keyed by scope (a context name, or global), source and key:

| Source | Scope | Keys | Recorded at |
|---|---|---|---|
| task state | context | `tasks` | each load: are the context's task files readable; its data age is `context.json`'s `tasks.observed_at` |
| ticket adapter | context | the ticket key | each `info` run (not cache hits, which `fetch.rs` decides) |
| session records | global | `sessions` | each load: is baton's state directory readable (see "Sessions: the baton state directory"); a context with no directory yet is fine |
| tmux | global | `list-panes` | each load in the engine and `--doctor`; never in tests |
| baton frontend | global | `version` | `frontend.sh version`, at start and on `R` |

- Each source keeps its last success, its last failure (time, kind, message, key), the keys
  whose latest call failed, and the time the data now served was fetched. **Degraded** means at
  least one key's latest call failed, which is also when those keys are served stale (see
  "Failures, staleness and logging").
- Kinds: a ticket failure keeps the adapter contract's kind (`unavailable`, `timeout`,
  `error`). Elsewhere the message decides: `timeout`, `auth`, `network`, else `error`. A ticket
  `not_found` is an answer, so it counts as a success (the task's own row still shows it).
- A failing ticket key that is not asked again for an hour is dropped: tickets are re-asked on
  a TTL while the task is visible, so silence means the task went away. Task-state,
  session-state, tmux and frontend keys are only re-asked on a load and are never dropped.
- Rows exist from the first load for every source a context uses (the ticket adapter only when
  it has an `info` command), reading `not asked yet` until called.
- **TUI.** `H` opens the Health view: the build, the baton, state-directory, data, cache and log paths, then
  one row per source with state, last success, data age and last error. While anything is
  degraded the header shows `⚠ N sources degraded · H`.
- **Headless.** `--doctor` prints the same report as text and exits 1 when a source is
  degraded. `--dump` carries it as `health`.
- The health view reads; it never retries. `R` re-asks everything.

### Failures, staleness and logging

The ticket cache follows these rules, implemented once in `fetch.rs` (`KeyedCache`). Tracker
and forge failures are baton's: its files keep the last good data, and their age says how old:

- **Single-flight per key.** A request for a key whose fetch is already running waits for that
  fetch and shares its result, so two joins (the background warm-up and the real one) never run
  the adapter twice for the same key. A forced refresh joins a running fetch too.
- **Stale on error.** Each entry keeps the last good value and the last failure separately. When
  the latest outcome is a failure and there was ever a success, the last good value is served,
  however old, with `ticket_stale: {as_of, error}` beside it in `--dump`. The detail view shows "as of 14:02, refresh failed: …"; the row
  keeps its badge and text. Nothing is shown only when there was never a success.
- **Negative caching.** A failure is cached for less than a success, by class: `not_found` (the
  source answered: an adapter `not_found`) for half the success
  TTL; anything transient (unavailable, timeout, error) for a tenth of it, at least 15 s. Each
  consecutive failure doubles that, up to the success TTL. A success resets it. Ticket: 150 s
  and 30 s with the default `ttl: 300`.
- **On disk.** The whole entry (last good value, last failure, its streak) is saved after every
  fetch and read back at any age on a cold start, so a restart serves the last good values
  stale and does not retry every failing key at once.
- **Logging.** A failure logs one line: source, context, key, the error, and (for an adapter)
  the exit status and a stderr summary. The same failure (same source, context, kind and
  message, with the key masked) on any key within 15 minutes is counted rather than logged.
  The next one after that window logs a summary, `ticket info [ctx]: ticket source unavailable
  — ×58 across 30 keys since 14:02`. When every key in it has succeeded again it logs one
  recovery line, only if anything was suppressed. A ten-minute outage over 30 tickets therefore
  writes a handful of lines, not one per key per retry.

### Conversation

One orchestrator session talks about many tasks. The Conversation view shows one task's share of
it, so nothing about a task has to be found by scrolling the whole session.

- **Attribution** (`attribution.rs`, pure text) says which tasks a turn is about:
  - *Prompted*: every `[fermata <id>] …` or `[fermata <id> <decision> <kind>] …` segment of a
    prompt. A marker counts at the start of a line, outside code fences; the segment runs to the
    next marker. Queued messages arrive merged, so one prompt can hold several. A message typed
    while the turn runs is a `queued_command` attachment in the transcript and counts the same.
    Text Claude Code injects (task notifications, agent messages) is never a segment.
  - *Section*: every `### <task-id>` heading in the reply, outside code fences. A heading may
    name several (`### ctx-3, ctx-7`) or go on after the id (`### ctx-3: waiting on CI`). The
    section runs to the next heading of level 3 or higher, so `####` stays inside, and on through
    the turn's later text blocks; a message you queue into the turn ends it. Any id-shaped word is
    recorded. When a task's view leaves out other tasks' sections, a heading counts as another
    task's only if it shares this task's prefix or looks like an id (`ctx-7`, `AB-12`, `#12`);
    `Next-steps` and `Phase-1` are plain headings and hide nothing.
- **Writes** are what the turn did to a task: a `tracker.sh` write verb, a `SendMessage` to a
  worker whose description names the task, or an `Agent` launch that does. Shell commands are
  split roughly, not run: an id held in a variable is looked up in the same command, and one the
  command never sets counts as every id the command mentions, so a write is over-reported rather
  than missed. An id hidden in a script file or built at run time is not seen. Subagents' own
  writes are theirs, not the turn's.
- **Unattributed activity** is a write to a task the turn is not attributed to. It shows in the
  Conversation and the timeline as `unattributed activity (turn at MM-DD HH:MM)` and links the turn.
- **Turn records** (`turns.rs`) live in `<root>/turns/`, one JSON per turn, pointers and not
  copies. They are written from the session's event log (see "Sessions: the baton state
  directory"), for a session with a Claude Code transcript pointer. `<session>.open.json` is the
  running turn: the transcript and its length when fermata read the `prompt` line, and the ids in
  the prompt. The `turn-end` line replaces it with
  `<session>.<prompt uuid>.json`: byte range, prompt and last-entry uuids, times, prompted ids,
  section ids and writes. A second turn end in the same turn rewrites the same record. A turn about
  nothing that wrote nothing is not kept, unless it could not be read. Records go after 30 days.
- **The transcript is the truth.** The turn end scans it from the recorded length and splits it at turn
  starts: a user entry with text of its own (not a tool result, skill text, compact summary or
  sidechain) and a `promptId` different from the entry before it. An interrupted turn never
  reaches a turn end; the next one keeps its starting point, so the scan finds both. With no
  starting point (the prompt was read after its turn had begun, or while fermata was not
  running) only the last turn in the final 8 MB is taken, so turns that ended while fermata was
  not running are not recorded, except the last. A scan
  reads at most 32 MB. A transcript that cannot be read, or is cut short by that limit, still
  leaves a record, marked with the reason: the turn shows as unreadable, not as absent. What an
  unreadable turn was about may be unknown, so it shows on every task its session has other turns
  about, as one that may be about this task.
- **Which sessions.** Home sessions (no `leaf`): a session on a task is that task's already and
  is shown whole. A worker's description comes from its `worker-start` event (fermata no longer
  reads an agent's subagent files), so a `SendMessage` to a worker counts as a write to the
  tasks its description names when it is addressed by its id, and to the ids in its name.
- **Reading a turn** seeks to its range, checks the prompt's uuid there and else searches the
  file for it. It reads past the recorded end to the next turn start, because the last reply can
  reach the file after Stop fires. The running turn is read live.
- **What a task sees of a turn.** Its own segments; its own `###` sections; and, when the prompt
  named it, reply text outside any section. Other tasks' sections and segments are left out.
  Tool calls are listed only when the turn was prompted for this task, since a sweep's tool
  calls belong to no one task.
- **The view** merges, oldest first: turns, every decision with its replies and outcome
  (from the task file's `decisions`, resolved ones included, read when the view opens), worker and worktree-session transcripts,
  notes, and unattributed activity. Each entry says where it came from. Runs of tool calls from
  one source collapse to one line, as do a worker's brief and injected text (`Enter` expands).
  `t` opens the transcript behind the entry under the cursor, at that point. A decision reply
  that is also a shown segment is listed once. If the file has no decisions part (baton has not read it) the loaded
  ones are shown; a transcript that cannot be read is a line. Each transcript contributes at most its last 4 MB,
  with a line saying when it was cut.

### Sessions: the baton state directory

fermata reads sessions; it no longer records them. baton's hooks write each session's live state,
in a format baton defines, to its **state directory**
(`${XDG_STATE_HOME:-~/.local/state}/baton/contexts/<context>/`, the contract is baton's
`references/state.md`). fermata watches that directory through the `baton-state` library, the
same crate the writer uses, so writer and reader cannot drift. It registers no agent hooks, keeps
no session records and opens no agent's own files, apart from following a session's optional
transcript pointer. So a session of any agent baton supports (Claude Code, kiro) shows the same
way. (Until fermata 0.4.0 it had its own Claude Code hooks, `fermata hook`, and records under its
data directory; see "Retired" below.)

- **One reader.** `state.rs` is the one place that reads sessions. It lists every
  context's `sessions/` and `events/` (task files and `context.json` are read in `core.rs`,
  through the same crate), and turns each session file into fermata's
  `Session`, so the views, routing and the API keep one shape:

  | fermata `Session` | from the session file |
  |---|---|
  | `session_id`, `agent`, `context`, `role`, `leaf` | the same fields |
  | `claude_pid` (kept for `/v1`) | `pid`: the agent's process, whatever the agent |
  | `tmux_target`, `tmux_session`, `tmux_pane_id` | `tmux`: `session:window.pane`, `session`, `pane_id` |
  | `worktree` | `launch_dir`, else `cwd` |
  | `status` | `status`; `dead` when `pid` is set and gone and it isn't `ended` (the contract's rule) |
  | `status_message`, `prompt_open`, `prompt` | `waiting` (below) |
  | `last_prompt`, `last_tool`, `last_message`, `tool_calls`, `idle_since` | the same fields |
  | `session_start`, `last_activity`, `closed_at` | `started_at`, `updated_at`, `ended_at` |
  | `transcript_path` | `transcript.path` |
  | `description` | fermata's own names (below) |

- **Live and closed.** Live is every session that is neither `ended` nor dead; closed is the
  rest, newest first. baton removes a task's sessions with its worktree and prunes home sessions
  a week after they end, so the closed list needs no cleanup of fermata's own.
- **Only baton sessions.** A session outside every baton context writes nothing, so fermata does
  not see it. That is the decision behind the directory: fermata is a baton dashboard.
- **Waiting.** `waiting.kind` and `tool` give the dialog: a `question` asked with
  `AskUserQuestion` is `prompt_open` `AskUserQuestion`, a `dialog` from `ExitPlanMode` is
  `ExitPlanMode`, a `dialog` with no tool (an elicitation) is `elicitation`, and a `permission`
  is `permission`. A `question` with no tool is the agent's own "waiting for input" and opens no
  dialog. `prompt` carries the text and options, the mirrored decisions (see "Prompts") and, for
  a question asked several at once, every question: the session's `question` events written
  with `at` equal to `waiting.since`.
- **Events.** `state.rs` reads every `events/*.jsonl` from a remembered offset (the contract's
  incremental reader) and keeps, per session, what the views use: prompts, turn ends, questions
  and answers, workers, and lifecycle steps. Each log is read once from its start when fermata
  starts. The effects below (receipts, mirrors, turn records) run only for lines past the
  offset saved in `<root>/state-offsets.json`, so restarting fermata neither repeats nor skips
  them. On the very first run (no offsets file yet) every log starts at its end, so old history
  is not acted on late; after that, a log with no saved offset is new and is read from its
  start. One pass runs at a time, under `<root>/.state-effects.lock`, so two fermata instances
  never both act on a line.
- **Names.** Describe keeps `description` in `<root>/names.json` (session id → text), under the
  store lock. It is fermata's own label, not session state.
- **The session log** (`l`) is the session's lines of its event log, rendered one per line:
  started, prompt, question, answer, permission, turn end with the end of its message, worker
  started and stopped, lifecycle steps and the end. The timeline reads the same lines.
- **Watching.** The engine watches `contexts/` recursively (`FERMATA_STATE_DIR` overrides where
  that is), from the moment it exists: baton creates it, and fermata looks again every minute.
  Dot files (locks, temporary files) don't count. A change re-reads the snapshots and the new event
  lines, re-matches sessions to tasks and re-badges, as the old records did; it never calls the
  tracker. A file that doesn't parse, or has a newer `schema`, is skipped and logged once; its
  last good copy is kept.
- **Retired.** `fermata hook`, the `fermata` Claude Code plugin's hooks and fermata's `sessions/`,
  `closed/` and `logs/` directories are gone, and so are ccmon's records as a fallback, the
  unlinked-worker warning (`workers.warn_unlinked`, which needed a hook's output) and the sweep's
  ending of dead records. `fermata hook <event>` still exists as a no-op that reads its input and
  exits 0, so a machine still holding the old plugin gets no hook errors; uninstall it with
  `claude plugins uninstall fermata@maestro`. Old records are left where they were and ignored.
- **Dead sessions** need no sweep: deadness is derived from `pid` on every read. The minute sweep
  now syncs mirrored prompts and prunes deliveries and turn records. A dialog closed with `Esc`
  and no failure event stays open in the state until the session's next event: that is the
  writer's to settle, and fermata no longer edits session state.

### Launches

Only an agent's own session-start hook writes a session file, so an agent that never got that far
(sat at Claude Code's folder-trust prompt, crashed on launch, binary missing) left a pane and no
session. Input for its task then went to the orchestrator as if the task had no session at all.
baton now writes a **launch record** (`<context>/launches/*.json`, baton `references/state.md`) in
the pane before the agent starts, and the agent's hook deletes it once its own session file is
written. `baton:start` writes the same record earlier, before its launcher, with no pane or pid; a
launcher that never runs baton's launch step leaves it that way, so such a record can be starting
or not started but never failed, and has no pane to open.

- **Read** by `state.rs` beside the sessions (`Context::launches()`), with the same rules: a file
  that doesn't parse is logged once and its last good copy kept. Each becomes fermata's `Launch`,
  with two facts checked as it is read: its `pid` is gone, and its `tmux.pane_id` is no longer a
  pane (the pane table is read only when some record names a pane).
- **State**, worked out at `now` and never written: `failed` when its process or its pane is gone;
  else `starting` for baton's `STARTING_SECS` (90 s) after `launched_at`; else `not-started`. The
  state document is rebuilt every 5 s, so `starting` turns `not-started` on time alone.
- **Joined** to a task by context and leaf, else by its `launch_dir` being one of the task's
  worktrees, the newest when several. A task with a live session of its own has no launch: a live
  session always wins, and a launch whose pane a live session now runs in has been taken over.
  A home launch (`role: home`) is never a task's and never a routing target; fermata does not show
  it.
- **Shown** on the task's row (after the title) and in its detail (`session` line):
  `starting…`; `agent didn't start (trust prompt? crash?) — w: open the pane`; `launch failed`.
  `/v1` has it as the task's `launch`. The badge is not changed.
- **Routed**: see "Routing input", step 2. `w` opens its pane, `o` at the prompt too.

### Session actions

- Sessions come from the state directory (see "Sessions: the baton state directory"); fermata
  writes nothing there.
- **Describe** sets the session's name in `<root>/names.json`, under the store lock.
- **Close** (confirm: `y` kills the agent and the pane, `k` kills the agent only):
  1. SIGTERM the session's `pid`, wait up to 2s, then SIGKILL. The pid is only signalled if `ps`
     names an agent (`claude`, `node`, `kiro-cli`), which guards against pid reuse.
  2. Optionally `tmux kill-pane` on the pane resolved by PID (see "Pane resolution"). The pane is
     resolved before step 1, while the agent still runs in it. Without a PID match it is left
     open and the result says why: close never kills a pane by its recorded address.
  The session's own end event (or, for a killed agent, its dead pid) moves it to the closed list.
- **Relaunch** is the one way a session is started again, shared by reopen and restore. The
  command comes from baton's frontend command: `frontend.sh --context <the session's context> resume-argv <id>
  --agent <the session's agent> --dir <worktree> --format sh`, so fermata knows no agent's
  command line. It runs `$SHELL -lc '<that>; exec $SHELL -l'` in the worktree:
  1. in a new window of the session's tmux session if that session exists;
  2. else, if `FERMATA_RELAUNCH` is set, that command line through `sh -c`, with `{session}`,
     `{worktree}` and `{session_id}` replaced by the values, each single-quoted (for a layout
     tool such as tmuxinator; the command must start the session itself);
  3. else in a new detached tmux session named after the session.
  No unattended flag is passed, which many setups disallow. When baton or the seam can't be
  reached the relaunch fails and says why; nothing falls back to a hard-coded command.
- **Reopen** (confirm) relaunches a closed session, named `resume-<id prefix>` when it has no
  tmux session.
- **Snapshots.** `B` (or `fermata snapshot save`) writes `snapshots/<UTC time>.json` and a copy
  as `snapshots/latest.json` under the store root: one entry per live session whose agent still
  runs and that has a worktree and a tmux session (`tmux_session`, `worktree`, `branch`,
  `session_id`, `agent`, `context`, `status`, `last_activity`). `L` (confirm, or `fermata
  snapshot restore`) relaunches each entry of the latest snapshot unless its session is still
  live, its worktree is gone, or its tmux session already existed; a second entry for a session
  this restore created gets a window in it. An entry from before `agent` was kept is a
  `claude-code` one. The result names every skip. `fermata snapshot list` prints the latest.
- Every live effect goes through a `System` trait. `RealSystem` does the work; `FakeSystem`
  backs the unit tests, which run against scratch state directories; `DryRunSystem` is the
  `--dry-run` path.
- **Checked live** (2026-11-21, against a scratch claude session in its own tmux session, with
  the old records): jump, quick reply, describe, the log and transcript viewers, close with `k`
  and with `y`, the closed list and reopen, snapshot save and restore, and `fermata goto` both
  finding a running fermata and starting one. Known gap: an empty description cannot be set to
  clear one.

### Jumping to fermata

`fermata goto`, meant for a tmux key binding (`bind-key C-g run-shell 'fermata goto'`), jumps to
the running fermata: the pane whose `pane_current_command` is `fermata`, preferring one in the
tmux session `$FERMATA_SESSION` (default `fermata`). With none running it starts fermata in a new
window of that session, or a new detached session of that name, by `send-keys` so the shell
survives fermata exiting, and jumps there. Inside tmux it switches the client; outside it
attaches.

### Prompts

A task session that asks something in its own pane used to only flip the badge: the question and
its options were not shown, and a session could sit for hours at a four-option dialog while the
Decisions view showed an older, answered decision. Now what a pane is asking is shown, and a
question is a decision like any other.

- **The prompt on the session.** `prompt` on fermata's `Session` is built from the state
  file's `waiting` (see "Sessions: the baton state directory"): `kind` (`question`, `plan`,
  `permission`, `elicitation`), `text`, `options`, `at` (`waiting.since`), the ids of the
  `decisions` that mirror it, and `tool`. Texts are cut at 2000 characters.
- **The seam.** `prompts.rs` owns the mirror. Its verbs are `pose` (a question is open in a
  task's session), `answer` (the session's event log has its answer) and `sync` (bring the
  tracker in line); it writes through the `Frontend` trait's `decide` and `resolve`
  (`frontend.sh`), so it is backend-agnostic, and reads a decision's status from the task file. `permission` and `plan` dialogs are never mirrored: their options are not a
  decision anyone else can act on.
- **Posing.** When the engine reads a worker session (one with a `leaf`) whose `waiting` is an
  `AskUserQuestion` question it has no mirror for, it mints one decision id per question (the
  session's `question` events at `waiting.since`), writes `<root>/prompts/<id>.json` keyed by
  the session and `since`, and syncs. Options are the labels; a `(Recommended)` label is the
  recommendation; posed `--by session`. A question in a home session, or one fermata was not
  running to see, is not mirrored. This is a safety net: baton tells every session never to open
  a picker, and to ask in numbered plain text with `tracker.sh ask` instead (baton's
  `references/asking-questions.md`), so a home session's questions reach Decisions too. An answer
  picked here is typed as `Option N: <label>`, prefixed `[fermata <task> <decision> answer]` like
  any decision reply.
- **Closing.** Whether a mirrored question is still open is read from the session's state file,
  never from a separate event that could be missed: it is open while the session's `waiting` is
  that `AskUserQuestion` with the same `since`. When it no longer is, the session moved past it;
  when the session is ended, dead or gone, the session ended. `sync` then resolves the decision
  with that as the outcome, or with the answer (`answered in the session: …`) when an `answer`
  event for the question followed (baton writes `<question> → <answer>`), and deletes the file.
  A decision the task file already shows resolved is only forgotten; one the file's
  `decisions` (once read) does not hold was never recorded, and is forgotten too.
  A decision answered elsewhere is left to the orchestrator, like any answered one, unless the
  session received that answer; while it still may (held, or sent within 10 minutes), it waits.
  Only ids fermata itself minted are ever touched.
- **Sync** runs when the state changes and from the engine every minute (not in `--dry-run`),
  one at a time under its own lock. Posing is `decide --id`, so a retry after a lost answer finds
  its own decision and is not a duplicate. The context is the session's own. A question that
  closed before it was ever recorded is dropped, and one that keeps failing to close is given up
  after 14 days. A failed call is logged and retried by the next sync; a backend without the
  verbs, or a task it does not know, is not retried for posing.
- **Answering in either place.** A reply in fermata is recorded with `reply` and its delivery is
  held while the dialog is up, as for any dialog; nothing is ever typed into it. Answering in the
  pane makes a held reply `note only` ("answered in the session"); dismissing the dialog lets the
  held reply through, so the session gets it as its next prompt.
- **What is shown.** `prompts::apply` adds the open dialog to the task's decisions when no
  mirrored decision stands for it: at once for a question (until the tracker has it), always for a
  permission, plan or elicitation dialog. A tracker decision whose dialog is open says "open in
  the pane". Only a structural dialog (`delivery::open_prompt`) becomes a decision: a session idle
  at its input line with no dialog is never one: fermata does not read its last message. A session
  that wants an answer records it with `tracker.sh ask`, or baton's turn-end hook records the
  question for it, and that decision is what shows. An older record
  with no `prompt` falls back to its `status_message`, so no dialog is ever textless.
- **What an idle session waits on** (`prompts::waiting_on`, also the API's `waiting_on`). Read
  from baton's records alone, never from the session's last message: the task's declared state,
  verbatim (`TaskState::text`: `waiting on you: restart the router`, `waiting-on-review PR
  #4`). When baton's turn-end marker (the session's `declared_state`) is `stale` or `none`, the
  turn ended without declaring one, and the line reads `idle, state not declared`, followed by
  `(declared earlier: …)` when an older state exists (baton `references/declared-state.md`, "The
  turn-end marker"). A session with no marker (a home session, or a record from an older baton)
  shows its task's declared state if any, else its recap, Claude Code's `away_summary` transcript
  entry when none of your prompts follows it (read for idle sessions only, again only when the
  transcript changes); else nothing. The detail pane's session line shows it too, but while the
  task has an open decision the line is reduced to the session's status, since the decision
  already says it.
- **Dialogs that close without an event.** `Esc` on a dialog usually ends the turn with no Stop.
  Claude Code sends `PostToolUseFailure` for it, which baton's hook turns into `idle`; when it
  does not, the session stays waiting until its next event (see "Sessions: the baton state
  directory").
- **Known gaps.** A permission that was approved stays listed until the next tool call or stop.

### Answer delivery

Routing used to be fire-and-forget: an answer was noted as sent whether or not the session ever
saw it. Answers were lost to dialogs, glued together, or mangled, and nothing showed it.

- **Record.** Each routed answer writes `<root>/deliveries/<id>.json` (`delivery.rs`): task,
  text, the exact payload typed, the route, the target session id and pane, a **state** and its
  timestamps. Records older than 14 days are pruned by the engine's sweep. `--dry-run` writes none.

  | State | Means | Detail shows |
  |---|---|---|
  | `delivered` | typed into an idle pane | `sent to a:1.1`, then `received 14:02:11 (hook)` |
  | `queued` | typed into a `working` Claude Code pane, which queues it | `queued: a:1.1 is busy` |
  | `held` | the pane had a dialog open, or is an agent that must not be typed to while busy (below); nothing typed | `held: a:1.1 is at a permission prompt; sent when it closes` |
  | `note_only` | no session, no orchestrator, the pane could not be found, or it no longer ran its agent when a held answer could be sent | `note only: <reason>` |
  | `failed` | `tmux send-keys` failed | `send failed: …` (red) |

- **Receipt.** Each `prompt` line in a session's event log marks every pending delivery for
  that session (or its tmux pane, should the session id have changed) whose payload, whitespace
  squashed, appears in the prompt's text. That catches two answers merged into one prompt and
  re-wrapped text; a mangled prefix does not match, so it is reported. As a cross-check for
  prompts the log missed, the engine looks for the payload in the session's transcript, when it
  has a Claude Code one (a user, attachment or queued-input entry no older than the send), for up
  to an hour after sending.
- **Not yet received.** A sent answer with no receipt after 30 s turns red, unless its session is
  still `working` (Claude Code submits queued input when it next stops), which extends the wait to
  10 minutes: `sent 14:02:11, not yet
  received`. The status line announces it once, and `A` in the task's detail **resends** it: the
  same text through a fresh route, recorded as a new delivery with `resend_of`, the old one
  marked `superseded_by`, and no second tracker note. A resent decision reply keeps its
  decision and kind (both kept on the delivery record) and is not replied a second time.
  The old record is marked before anything is typed, under the store lock, so a delivery is resent
  once however many clients ask, and not after it was received. Only a task's latest unreceived
  answer can be resent, and not once its decision is resolved.
- **Holding.** A session's open dialog is its state file's `waiting` (see "Sessions: the baton
  state directory"): an `AskUserQuestion` or `ExitPlanMode` call, a permission request or an
  elicitation, until the session's next prompt, tool call, stop or the dialog's own result.
  Routing re-reads the session's file at send time (the engine's copy can lag a dialog opening)
  and holds rather than types. Whenever sessions change, and every 5 s, the engine releases held
  answers whose session has left the dialog (and, for an agent that is held while busy, is no
  longer `working`): under the store lock, so two fermata instances never both send one. A held
  answer whose session ends, or whose pane no longer runs its agent, becomes `note only`. Known
  gap: after an approved permission the wait stays until the session's next tool call or stop,
  so the answer waits until then.
- **Per agent.** What typing does depends on the agent in the pane, which the session file names
  (`agent`), so the rules are a table in `routing.rs`, one row per agent:

  | agent | while `working` | before typing |
  |---|---|---|
  | `claude-code` | type it: Claude Code queues input and submits it when the turn ends (`queued`) | `C-u`, to clear anything already in the input line |
  | `kiro` | **hold** it until the session is `idle`: kiro takes text typed into a busy pane as a steering message, which can replace the rest of the running request (`docs/kiro-agent-plan.md`, Appendix A) | nothing: clearing kiro's input line is unverified |

  An unknown agent gets the kiro row, the cautious one. A pane is an agent's pane when it is
  found by the session's PID, or its command is the agent's (`claude`, `kiro-cli`); a pane that
  isn't still needs a yes, as before.
- **Logging.** Every routed, released, resent and received answer logs one `INFO` line (task,
  context, route, pane, session, state, text length; never the text). These are the only `INFO`
  lines.

### Routing details

- Text is flattened to one line before sending (a newline would submit early), then typed with
  `tmux send-keys -l` and a separate `Enter`. For a Claude Code pane, `C-u` goes first to clear
  anything already in its input line; a real answer once arrived prefixed with stray characters.
  A pane that cannot be resolved falls back to note only.
  Keys of two texts never mix: typing holds `typing.lock` under the store root, across processes.
- tmux ends a command at an argument's final `;`, so one is escaped.
- The check for a pane that does not run Claude Code applies to the task's session, the orchestrator
  and quick replies. What the user said yes to is one pane in one state; if that has changed, the send
  asks again.
- Routing and notes go through `Tmux` and `Frontend` traits. Unit tests use fakes; one ignored
  test (`cargo test -- --ignored`) drives real tmux against a scratch session it creates and kills.
- Logs (warnings and errors, plus one `INFO` line per answer delivery; 1 MB then rotated once) go to `~/Library/Caches/fermata/fermata.log`
  on macOS, or `$FERMATA_LOG`.

### Pane resolution

`panes::resolve(table, session, use)` is the one way a session's pane is found. Every pane action
(input routing, quick reply, jump, close) targets the stable pane id (`%NN`) it returns, never
the recorded address.

- **The table** is `tmux list-panes -a -F '#{pane_id}\t#{pane_pid}\t#{session_name}:#{window_index}.#{pane_index}\t#{pane_current_command}\t#{pane_current_path}'`
  plus `ps -A -o pid=,ppid=`, read together. Reads are cached for 2s (`panes::CACHE_TTL`); close
  always reads fresh. Both `Tmux` (routing) and `System` (session actions) expose it, so the fakes
  can supply one.
- **By PID first.** The pane whose `pane_pid` is the session's `claude_pid`, or one of its first
  three ancestors (the pane's shell, or a wrapper above it). A dead pid matches nothing.
- **Fallback, for interaction only:** the pane at the recorded `tmux_target`, but only when its
  `pane_current_path` is the session's worktree. Otherwise "session pane not found; it may have
  closed", and routing keeps the note only.
- **Destructive use never falls back.** Close needs a PID match, and also that `ps` names the pid
  an agent (`claude`, `node`, `kiro-cli`); otherwise it leaves the pane open and says why.
- **Agent panes.** A pane found by PID, or whose `pane_current_command` is the agent's
  (`claude`, `kiro-cli`), is treated as the session's agent: no confirmation, and typed to by
  that agent's row of the delivery rules (see "Answer delivery").
- **Display.** The sessions table, task detail and input labels show the resolved address, with
  "(moved)" when it differs from the recorded one. Closed sessions keep the recorded address.
- Tests cover a moved pane, a dead pid with a matching and a mismatched path, a refused close, and
  a wrapper ancestor. The ignored real-tmux test resolves a pane through its child process after
  a split has moved it.
- baton's session-start hook records the stable `$TMUX_PANE` as `tmux.pane_id` beside the address.
  Pane resolution does not use it yet; it could prefer it when live and keep PID resolution as
  the check and the fallback.

### Layout and colour

**Breakpoint.** `ui::split(width)` is the one rule. At 140 columns or more the detail view is
split: the list column takes `width * 3 / 10` clamped to 40–56 columns, the detail the rest (at
140 that is 42 + 98, so the detail keeps the width of an ordinary 100-column terminal). Below
140 it returns no split and the detail fills the screen, as before. The rule is a pure function
of the current width, evaluated on every draw, so a resize switches layout live; nothing about
the selection or the open item depends on it.

**Wide detail.**
- The left column is the list the detail was opened from: Tasks (id and title, with the badge
  as a coloured `●` and the pin star) or Decisions. Its cursor is that list's own cursor, so it
  is still on the same item when you go back.
- Focus starts on the list. `j`/`k`/`g`/`G` move the list and the detail follows: it switches
  to the selected item and reloads its timeline. `Tab` (or Enter) moves focus to the timeline,
  where `j`/`k` and Enter work as in the narrow view; `Tab` again returns to the list. The
  focused pane's border is the accent colour.
- In the narrow layout focus is irrelevant: `j`/`k` always move the timeline, as before. A
  resize keeps the focus value, so going narrow and back restores it.

**Active pane.** In every view with more than one pane, the pane `j`/`k` drive has a bold
accent-coloured border; the others have the plain one. That is the list column or the timeline
in the wide detail, the timeline in the narrow detail, and the list in the Decisions view. The
item preview under the timeline never takes focus: `J`/`K` scroll it from wherever focus is, and
moving the timeline highlight resets it to the top.
- If the item under the detail leaves the list (a reload dropped it), the detail moves to
  whatever the list cursor is now on.

**Palette.** Every colour comes from `theme.rs`; no widget names a `Color` itself. It uses the
16 named ANSI colours only, which every terminal theme tunes for its own background, and never
uses white, black or yellow for text that is not on a fixed background.

| Role | Colour | Used for |
|---|---|---|
| id | magenta | task/bead ids and ticket and epic keys |
| pr | blue | PR numbers (`#42`) |
| accent | cyan | active tab, focused border, input prompt, timeline source, a Sessions row's index key (bold, so it reads as a key to press) |
| dim | dark gray | labels, ages, timestamps, keys line |
| selected | dark gray background | the cursor row |
| badges | as listed under "Badges" | state badges |

Ids and PR numbers are coloured wherever they appear as text: the task, decision and session
lists, the detail header and fields, the timeline, notes and decision text. Free text is
scanned by `theme::Marks`: the ids of every task in the snapshot and every ticket and epic key,
matched as whole words, plus `#<digits>`. The transcript viewer is not scanned; it colours by
speaker.
