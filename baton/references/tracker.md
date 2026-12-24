# The tracker provider interface

baton talks to a task tracker through **one seam**: `scripts/tracker.sh`. No skill, script or
hook invokes a backend tool directly. `task_tracking.type` in a context's `context.yaml` selects
which backend answers, and that selection is the only place in baton that knows what the backend
is.

This file is the contract. It documents the verb set, the shapes that cross the seam, and what a
new backend has to implement. Read it before adding a verb, a backend, or a caller.

```
  skills, scripts, hooks
          │
          │  tracker.sh <verb> …            ← the only thing callers may use
          ▼
  scripts/tracker.sh                        ← dispatch: reads task_tracking.type
          │
          ├─ scripts/tracker/beads.sh       ← implemented
          ├─ scripts/tracker/jira.sh        ← not built; sketched at the end of this file
          └─ scripts/tracker/github-issues.sh
                    │
                    ├─ scripts/tracker/lib-registry.sh   ← shared by every backend whose
                    │                                       substrate is an append-only
                    │                                       comment stream (all three)
                    ├─ scripts/tracker/lib-state.sh      ← shared by every backend: the
                    │                                       declared-state vocabulary
                    └─ scripts/tracker/lib-decisions.sh  ← shared by every comment-stream backend: decisions
```

## Why a seam at all

`task_tracking.type` shipped in the very first `context.yaml` and was never dispatched on: every
skill read `task_tracking.dir` and ran `bd`. Fourteen skills did, and the count grew with each
new skill, because with no seam to reach for a new skill just adds its own direct calls. The
declared extension point did nothing, and porting to any other tracker meant touching all of
them.

The second reason is the **branch registry** below. Recording which branches a task has spawned
is a tracker write, and doing it beads-specifically would have to be redone for the next
backend — so the registry is defined as verbs on this interface, not as `bd` calls in a skill.

## Calling it

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"
"$TRK" get "$LEAF"
```

That two-line resolve-with-fallback is the same shape every other baton helper uses; keep it.

Options accepted before the verb:

| option | meaning |
|---|---|
| `--context <file\|->` | pre-resolved context JSON (`-` reads stdin). Default: run `resolve-context.sh`. Pass this when you already have `$CTX` — it saves a resolver call per verb. |
| `--tracker <dir>` | override the tracker location (`task_tracking.dir`). |
| `--type <name>` | override the backend. Only `baton:configure` needs this, to set a tracker up before any context exists. |
| `--fresh` | read verbs only: ask the backend rather than the read cache, and refresh the cache with the answer ("Keeping the store fast", below). For a caller that must see a write made around the seam (`bd` by hand). |

`tracker.sh` exports `BATON_TRACKER_DIR` (the resolved, `~`-expanded `task_tracking.dir`) into
the backend, and the beads backend turns that into `BEADS_DIR` on every invocation. It also
exports `BATON_TRACKER_CONFIG`: the context's whole `task_tracking` block as JSON (`{}` with no
context). That is where a backend reads **its own** settings — beads' `bd_bin` and `bd_version`
below — so the dispatcher never learns a backend's keys, just as it never learns a backend's
tool. An explicit `--context` is always read for this, even alongside `--type` and `--tracker`. **A caller no
longer needs to export `BEADS_DIR` itself** — that was the ambient-drift footgun `baton:beads`
Step 2 exists to catch, and going through the seam removes it by construction.

### Writes reach the state directory

After any write verb succeeds (`create`, `update`, `claim`, `close`, `reopen`, `label-add`,
`label-remove`, `link`, `note`, `state`, the registry verbs and the decision verbs; `ask` through the
two it is made of), `tracker.sh`
reads the task back (`get`, plus `decisions --all` or `list-branches` when the verb touched those,
in one `get-many` where the backend has it)
and writes it into the task's file in baton's state directory, so a frontend reading only those
files sees the write at once ([state.md](./state.md), "How baton writes it"). It happens in the
dispatcher, after the backend has returned, so a backend implements nothing for it and a caller
does nothing for it. It never changes the verb's output or exit status: a failed read-back or state
write is one line on stderr (a `baton-hook` too old to know `observe` is skipped silently, like a missing one: `baton:doctor` reports it). It needs a resolved context (its name names the directory) and is
skipped with `BATON_STATE_WRITE_THROUGH=off`, which tests not about it set.

**A question and its answer also become events.** After `decide`, and after `reply --kind answer`,
the same write appends one `question` or `answer` line, with the decision's id, to the task's event
log ([state.md](./state.md), "events/"). So every decision is in the log however it was asked:
from any agent, skill or frontend. A repeat (`decide --id` again) adds no second line.

### Exit status

| code | meaning |
|---|---|
| 0 | the verb succeeded |
| 1 | usage error, unknown verb, unreadable context, missing backend |
| 3 | **not found** — the id does not exist in this tracker |
| 4 | **unsupported** — this backend does not implement this verb |
| 5 | **closed** — the task is closed and this verb refuses a closed task unless given `-f`/`--force` (today only `state`). Nothing was changed; stderr carries a `WARNING` naming the task, that it is closed, what was refused, and that `--force` applies it. |

3, 4 and 5 are distinct from 1 on purpose: a caller may reasonably continue past each
("no such bead in this context", "this backend has no registry", "that task already closed"),
and none is a bug. 5 refuses rather than applying with a warning, so a write that arrives after
the close (a skill running late, a relay replay) changes nothing unless its caller says it means
it.

**A missing tracker directory is a 1, and it has to be checked before the verb runs.** An
explicitly-passed `--context` that is unreadable or not JSON fails in `tracker.sh`; a context that
resolves but names no `task_tracking.dir` fails in the backend, up front, next to the
"is the tool installed" check. Neither may be left to the verb: `get` runs
`OUT="$(_bd show … 2>/dev/null)" || exit 3`, so a death inside the bd wrapper is swallowed by the
command substitution and re-reported as **not found** — a confident answer about a tracker that
was never opened. Nor may an empty directory be treated as "use the default": bd falls back to
discovering a `.beads/` under `$PWD`, so inside a member repo carrying its own tracker a failed
resolve silently redirects reads *and writes* to the wrong database.

## The verb set

Everything is JSON on stdout unless noted. Every verb that names a task takes its id as the first
argument after the verb.

### Core — reading

| verb | returns |
|---|---|
| `get <id>` | one **task object** (below). Exit 3 if unknown. |
| `get-many <id>… [--with decisions,branches]` | array of `{id, task, decisions?, branches?}`, one per id the tracker has, in request order, each id once; ids it does not have are left out (exit 0; `[]` for none). `task` is what `get` returns, `decisions` what `decisions <id> --all` returns, `branches` what `list-branches <id>` returns, each only when named in `--with`. **For loops over tasks:** one call instead of up to three per task, which on beads is one bd process instead of up to six (see below). A backend that does not implement it exits 4 and `tracker.sh` composes it from `get`, `decisions --all` and `list-branches`, exactly, leaving out a part the backend lacks (exit 4) and failing the call when a part fails, so a caller never needs a fallback of its own. |
| `list [--status <s>] [--label <l>] [--limit <n>]` | array of task objects. `--status all` for everything; `--status active` for every non-closed task (all of the backend's non-terminal states, unlimited unless `--limit` is given). |
| `ready` | array of task objects with nothing blocking them. |
| `children <id>` | array of task objects that are children of `<id>`. |
| `deps <id> [--direction down\|up]` | array of **edge objects** (below). `down` (default) = what `<id>` depends on; `up` = what depends on `<id>`. |
| `label-list <id>` | array of label strings. |
| `whoami` | object `{user, source}`: the name `claim` assigns tasks to on this tracker, so a caller can tell "mine" from "someone else's" by comparing it with a task's `assignee`. `source` says where it came from (beads: `BEADS_ACTOR`, `git user.name` read in the tracker's repo, else `USER` — bd's own actor rule). Exit 1 when it cannot be determined. **Optional:** a backend that cannot say exits 4 and leaves it out of `capabilities.verbs`; a caller then treats the user as unknown rather than guessing. |

### Core — writing

| verb | does |
|---|---|
| `create <title> [--description <t>] [--parent <id>] [--labels a,b] [--priority <n>] [--external-ref <ref>]` | creates a task; prints **only the new id**. |
| `update <id> [--status <s>] [--priority <n>] [--title <t>] [--description <t> \| --description-file <path\|->] [--external-ref <ref>]` | updates fields. The text flags **replace** — see below. `--external-ref ''` clears the external ref. |
| `claim <id>` | assign to the current user **and** set `in_progress`. One verb because every backend does both, and callers always want both. |
| `close <id> --reason <text>` | closes with a reason. |
| `reopen <id>` | reopens. |
| `label-add <id> <label>` / `label-remove <id> <label>` | one label per call. |
| `link <from> <to> --type <blocks\|parent-child\|relates-to\|discovered-from>` | records a dependency edge. |
| `note <id> <text>` | appends to the task's long-form notes. |
| `state <id> [-f\|--force] <state> [--on <t>] [--until YYYY-MM-DD] [--why <t>] [--next <t>] [--by <who>]` / `state <id> [-f\|--force] clear` | sets (or clears) the task's **declared state** from a closed vocabulary, stamped with when and by whom; prints the stored object. `waiting-on-me` and `waiting-on-action` claim an open task, and leaving `waiting-on-me` removes `needs-decision`. On a closed task it is refused with exit 5 and a warning unless `-f`/`--force` is given, which applies it (and never reopens or claims the task). The vocabulary, required fields and bookkeeping are in [declared-state.md](./declared-state.md). |

**`--priority` is a number, and `0` is the highest.** A backend maps it onto its own scale (beads
is `0`–`4` already, and passes it through).
`baton:start --review` creates its leaf at `0` so a tracker that sorts by priority on its own
agrees with baton's ranking (see "Ranking: review tasks waiting on you" below).

### Registry — branches created against a task

| verb | does |
|---|---|
| `record-branch <id> --repo <name> --branch <b> --worktree <p> [--status <s>] [--created <ts>]` | records that a branch now exists for this task. `--repo` is the member repo's **name**, not its path — see "Branch entry". |
| `list-branches <id>` | array of **branch entries** (below), oldest first. |
| `update-branch <id> <branch> <field=value> …` | records new values for one branch's entry. Refuses `branch=`: the name is the entry's key, not a field — rename with `rename-branch`. |
| `rename-branch <id> <old> <new> [--repo <name>]` | records that a branch was renamed: the entry keeps its whole history under `<new>` and lists `<old>` in `previous_branches`. Refuses when `<old>` has no entry, is in two repos and no `--repo` is given, or `<new>` already has an entry (that would merge two histories). Only the registry — use `scripts/rename-branch.sh` to rename git and the identity carrier with it. |

**`update --title` / `--description` revise a task's text in place; `note` does not.** `note`
appends to the long-form notes, which is the right shape for a running log and the wrong shape
for a correction — the original text stays exactly where it was, above the fix. Before these
flags the only way to fix wrong text in a body was a replacement task plus a tombstone closed as
superseded: a new id, orphaned references, and a closed bead for a typo-grade edit (hit
2026-09-08, when a captured acceptance criterion turned out to demand the opposite of what the
task was for, and a worker following it would have built the wrong constraint in). The rules:

- **They replace, never merge.** The new text is the whole new text. A caller wanting to keep
  part of the old body reads it with `get`, edits, and writes the result back.
- **An empty replacement is refused (exit 1)** — `--description ""`, an empty file, or an
  unreadable path. Blanking a body is not a correction, and an empty value is far more likely an
  unset variable or an empty heredoc than intent. Same for `--title ""`.
- **`--description-file <path|->`** is the long-body path: `-` reads stdin, so a multi-paragraph
  correction can be piped in with no shell quoting. It is mutually exclusive with `--description`.
  The backend reads the file itself rather than handing the path to its tool, so "empty means
  refused" holds regardless of what the tool would do with an empty file.
- **Text and non-text flags combine in one call** (`--status blocked --description …`), and a
  backend applies them atomically where its tool can.
- **`capabilities.update_fields`** lists what `update` can change on this backend
  (`["status","priority","title","description"]` for beads). A backend whose tracker cannot
  revise text — or cannot revise it through the credentials a workflow tool should hold — leaves
  `title`/`description` out of that list and **exits 4 when either flag is given, before applying
  anything else in the same call**, so a `--status` bundled with a refused `--description` is not
  half-applied. A caller that can degrade checks the list first; one that cannot fails loudly.

Only the two fields a caller has actually needed are editable. `acceptance_criteria` is a
separate task-object field and is deliberately not reachable from `update` until something needs
it — the same rule as the gate below.

**There is deliberately no "gate the parent on all its children" verb.** `baton:split` used to
prescribe `bd update --waits-for-gate all-children`; that flag does not exist in bd 1.1.0 and the
command has never worked. Rather than carry a phantom across the seam, the verb set leaves it
out: the parent/child edge already *is* the structure baton acts on (`baton:start` refuses to
worktree a parent with open children, and `deps` reports the edges), and "are all the children
done" is a query each backend answers its own way (`bd epic status`, a JQL rollup, a GitHub task
list). Add a verb for it when a caller genuinely needs one — not before, and not by inventing a
flag on `update`.

### Decisions — questions waiting on the user

| verb | does |
|---|---|
| `decide <id> --question <q> [--option <o>]… [--rec <n\|text>] [--by <who>] [--id <did>] [--supersedes <did>]…` | opens a decision on the task; prints **only the new decision id** (`d` + hex, e.g. `d4f2a91`). Adds `needs-decision`. `--rec` is an option number (refused if it names no option) or free text. `--id` exists for relay replay; a normal caller leaves it out. `--supersedes` names an earlier decision on the same task that this question replaces; each is resolved in the same call, after the new one is open, with outcome `superseded by <new id>` and `superseded_by` set. One already resolved is left as it is; one the task does not have is refused with exit 3 before anything is written. Exit 3 for an unknown task. |
| `ask <id> --question <q> --option <o>… [--rec <n>] [--by <who>] [--id <did>] [--supersedes <did>]… [--unless-asked-since <time>]` | how a session asks the user something: `decide`, then `state <id> waiting-on-me --why <q>`, then **prints the numbered question in baton's format** ([asking-questions.md](./asking-questions.md)) for the session to end its message with. The decision's id goes to stderr. It returns at once; the answer arrives later as a message. Needs at least one `--option` (a question with none is for `decide`), and `--rec` is an option number. Nothing is written for an unknown task (exit 3) or a closed one (exit 5). Exit 1 after the decision was recorded means only the state failed; stderr says so, and asking again would pose it twice. `--unless-asked-since` is for baton's turn-end hook: record nothing, print nothing and exit 0 when somebody else (a different `--by`) asked a decision on the task at or after that time, or an open one has the same question or the same options. |
| `reply <id> <did> --kind answer\|question\|response\|reopen --text <t> [--by <who>] [--via <channel>]` | records input on one decision. `answer`: the user's answer (the decision becomes `answered`). `question`: the user asked something about it (it stays `open`, with a pending question). `response`: the orchestrator answering that question (clears the pending question; the decision is the user's again). `reopen`: sends an `answered` decision back to `open` because its answer did not address the question; the text says why, and the earlier answer stays in `replies`. A `reopen` on an `open` decision changes nothing and exits 0, so a re-run or relay replay is harmless. Exit 3 for an unknown decision; exit 1 for a resolved one. |
| `resolve <id> <did> [--outcome <text>] [--by <who>]` | closes a decision: the orchestrator acted on it, or withdrew it. Idempotent. Resolving the task's last unresolved decision removes `needs-decision`. |
| `decisions <id> [--all]` | array of **decision objects** (below), oldest first: the unresolved ones, or every one with `--all`. |

**`ask` is the dispatcher's, not a backend's.** It is made of `decide` and `state`, so a backend
that has those has it, and relay mode records those two writes and needs no request of its own.

**Why these exist.** A decision used to be "the latest `DECISION`/`ANSWER` note while
`needs-decision` is set". In real use that hid a second decision behind the first one (the user
answered the newer one and never saw the older), let any later `ANSWER`-shaped note clear one (a
status note spelled `ANSWER (…): created follow-ups` hid an open decision for two hours), counted
a user's question about a decision as its answer, and broke on formatting (the keyword not at the
start of a line, a missing label, a hand-typed timestamp). Now:

- **Each decision has an id, and a task can hold several.** A task is waiting on the user while
  any of its decisions is `open`.
- **Only these verbs open, answer or resolve one.** A note, whatever it says, is never read as
  any of them, so free text can no longer hide a decision.
- **Every event is clock-stamped by the backend**, never by the caller: there is no flag for it.
- **A question is not an answer.** The caller says which it is (`--kind`). A frontend such as fermata
  sends input that ends in `?`, or is sent with its ask key, as a `question` (through
  `frontend.sh reply`).
- **Answered is not resolved.** `answered` means the user is done and the orchestrator has not
  acted yet, which a reader can show with its age so an answer nobody picked up becomes visible.
- **A replacement question closes the one it replaces.** A session that moves on (the design
  changed, so the old question no longer applies) poses the new one with `decide --supersedes
  <old id>`. Before this existed the old one stayed `open` for good: one task showed six open
  decisions, four of them already replaced, and every reader counted all six as waiting on the user.
- **An answer that answers nothing can be taken back.** Any `reply --kind answer` makes a
  decision `answered`, even when the text was about something else (the user typed "open the
  kiosk in my browser" into a decision's reply box). `reply --kind reopen` returns it to `open`,
  from the orchestrator that noticed or from a frontend at the user's word. `resolve` would be
  wrong there: the question still stands.

**`needs-decision` is maintained by the verbs**, as an index: `decide` adds it, and `resolve`
removes it once nothing unresolved is left. A reader that wants to know cheaply whether any
task is waiting can filter on the label without reading each task's records (`state.sh refresh`
still reads `decisions --all` for every task it refreshes). Callers should not add or remove it by
hand any more.

**Storage** is the same append-only comment stream as the branch registry, folded on read, for the
same reason; `scripts/tracker/lib-decisions.sh` holds the envelope, the fold and the verbs, so a
comment-stream backend sources it after `lib-registry.sh` and provides `_label_add` and
`_label_remove`. `capabilities.decisions` is `true` on a backend that has them. A backend without
them exits 4, and a reader falls back to the legacy notes below.

**Legacy decisions**: `DECISION (<ts>): <question> | 1) … | Rec: <n>` notes with the
`needs-decision` label, answered by a later `ANSWER` note. Readers still parse them during
migration, but nothing new should write them. Every unanswered one stays visible. An
`ANSWER` closes at most one: the one its head names (`ANSWER (user, re 19:11Z): …`, the question's
own stamp), else the `DECISION` just before it, if it is the first `ANSWER` since. Read with the
naming rule, not "the latest note wins", or one answer hides another question.

**In relay mode** (below) `decide` is minted its id by `tracker.sh` before it is recorded, so the
replay on the applying machine creates the same decision, and later relayed `reply`/`resolve` ops
name it. A relayed event is stamped when it is applied; the provenance note keeps the cloud
session's own time.

### Backend metadata

| verb | returns |
|---|---|
| `capabilities` | object: `{type, verbs:[…], update_fields:[…], registry:true\|false, decisions:true\|false, tools:[…]}`. `baton:doctor` reads `tools`; a caller can check `verbs` before using an optional one, and `update_fields` before relying on `update --title`/`--description`. `tools` names what *this context* runs — beads lists the configured `bd_bin`, not a hardcoded `bd`. |
| `health` | object `{type, tool, version, pinned, ok, checks:[{name, status, detail}]}`: is the backend's tool installed, the right version, and able to read this tracker? `status` is `ok`, `warn`, `fail` or `skip`; `ok` is false when any check fails. **Always exits 0** with a verdict — a check that cannot run is its own `skip` or `fail`, never a failed verb — and must answer when the tool is missing. Exit 4 when the backend has nothing to check. `baton:doctor` prints it. |
| `upkeep [--check\|--if-due\|--force] [--settle]` | keeps the store fast to open. `--check`: object `{due, reason, journal_bytes, last_run, last_full}`, without running the backend's tool. Default (`--if-due`): does the upkeep when due and prints `{ran, reason, detail}`; `ran: false` (exit 0) when not due or another run holds this tracker's lock. `--force` runs it whatever the check says. `--settle` first waits, holding the lock, for writes to stop landing, so a burst of writes costs one upkeep. Exit 1 when the upkeep itself failed. **Must never delete a task or rewrite history** (the tracker is shared). `tracker.sh` kicks `--if-due --settle` in the background after every successful write and `sync`, so a caller never calls it; see "Keeping the store fast" below. Exit 4 when the backend has nothing to keep up. |
| `install-tool [--version <v>] [--dest <dir>]` | installs the backend's tool at the context's pinned version (or `--version`). Verified before anything is replaced; prints one line naming what it installed. Exit 1 on any failure, with nothing installed. Exit 4 when the backend has no installer. Only `baton:doctor` calls it, and only after the user says yes. |
| `sync [--pull\|--push]` | best-effort tracker sync. Exit 4 when the backend has nothing to sync. Never forces. Callers reach it through `scripts/tracker-sync.sh` (below), not directly. |
| `sync-status` | object `{remote, url, branch, ref, ahead, behind}`: commits on the local branch not on the remote-tracking ref, and the reverse, **as of the last pull or push** — no network. Fails (exit 1, reason on stderr) when it cannot count, e.g. the ref does not exist yet; that must never read as "in sync". Exit 4 when the backend has nothing to sync. |
| `remote` | object `{configured, remote}` naming the sync remote, live — never a config comment. |
| `init <dir>` | create a brand-new tracker. Destructive-by-omission: only for a tracker that exists nowhere yet. |
| `bootstrap <dir>` | non-destructively connect to a tracker that may already exist. **This is the one to use** for a fresh clone or worktree. |

### Keeping the store fast

Two costs are paid on every tracker call, and both are kept down here rather than by callers.

**The seam's own.** Every call used to resolve the context afresh (two `yq` and two `jq`
processes, ~0.15 s) and read it with four more `jq` passes, whatever the backend.
`resolve-context.sh` now caches its answer per (cwd, `$BATON_CONTEXT`, `$BATON_WORKSPACES`,
registry) in `${XDG_CACHE_HOME:-~/.cache}/baton/context/`, served while it is strictly newer than
the registry and every registered `context.yaml` (one that appears or disappears is a miss). A hit
is checked with bash builtins and starts no process; an answer that printed a warning is never
cached; `BATON_CONTEXT_CACHE=off` bypasses it. `tracker.sh` reads everything it needs from the
context in one `jq` pass. Measured: resolving 0.15 s → 0.03 s; `tracker.sh capabilities`, which
starts no backend tool, 0.22 s → 0.10 s.

**The store's.** A store can get slower to open with every write. beads' embedded Dolt does, in a
step: with bd 1.3.1, a bare `bd show` on a 330 MB store takes 0.26 s with no chunk journal and
1.52 s after **one** write, flat from 84 KB of journal to 10 MB (jbh-nnz4; the time is spent
before bd prints anything, and `--readonly` does not avoid it). A GC folds the journal into table
files and the next open is 0.25 s again, with the history untouched (same head, same commits).
Reads far outnumber writes, so one GC after each burst of writes repays itself within two reads.
That is the seam verb `upkeep`, and `tracker.sh` triggers it where the cost comes from: after each
successful write verb and `sync` it starts `upkeep --if-due --settle` **detached** (every
descriptor redirected, so a caller's `$(…)` never waits on it). When nothing is due that costs a
`stat` and no backend tool. A run that did something, or failed, is appended to
`$XDG_STATE_HOME/baton/upkeep/upkeep.log`. `BATON_TRACKER_UPKEEP=off` turns the kick off (tests
that are not about it).

beads: due whenever `<dir>/embeddeddolt/*/.dolt/noms/` holds a journal, at most once a minute
(`BATON_UPKEEP_MIN_INTERVAL`). `--settle` waits until no write has landed for 20 s
(`BATON_UPKEEP_QUIET`), at most 2 minutes (`BATON_UPKEEP_SETTLE_MAX`). It runs
`bd gc --skip-decay --force` (1.4 s, light) and adds `--full` at most once a day to reclaim space
(2.4 s). Never decay, which deletes closed issues; bd 1.3.1's compact phase only counts commits;
**never `bd compact` or `bd flatten`**, which rewrite history every other writer shares.
`task_tracking.upkeep: false` turns the automatic run off. Stamps and a single-flight lock live in
`$XDG_STATE_HOME/baton/upkeep/`, per tracker and per machine, never in the tracker's git dir. A
server-mode store has no embedded journal and is never due here. `health` reports the store's
speed: a `speed` check times a one-row read and warns over 1.5 s, naming the journal size and the
last upkeep.

**Many readers at once.** What upkeep cannot fix is sessions queueing on one store: an embedded
store admits one process at a time, so with ~11 sessions (fermata refreshes, every session's hooks,
status, resume) each read waited behind the others; one `get` took 20 s at 3% CPU. Reads far
outnumber writes, and every write on a machine goes through `tracker.sh`, so the dispatcher
answers read verbs from a **read cache** it invalidates itself (jbh-j8az). It is in the seam, so
every backend gets it and implements nothing for it.

- **What.** `get`, `get-many`, `list`, `ready`, `children`, `deps`, `label-list`, `decisions` and
  `list-branches`: the answer's stdout, stderr and exit status, kept only for exit 0 or 3 (found,
  or definitely not found). `whoami` reads the environment, not the store, and is never cached.
- **Where.** `${XDG_CACHE_HOME:-~/.cache}/baton/tracker/<type>-<dir>/`, per tracker and per
  machine, `<dir>` being the tracker's physical path (two spellings of one tracker share a cache).
  No cache for a tracker directory that does not exist. It is a cache, not state: deleting it at any time is safe. A new tracker's directory
  drops those of trackers that no longer exist. Not the state directory, whose task records are
  the active tasks only, with text capped at 16 KiB: an answer served here must be byte for byte
  what the backend said.
- **Invalidation.** A generation token, replaced after every write verb, `sync`, `init` and
  `bootstrap` (whether the write succeeded or not, and whatever the cache setting of the process
  that made it). An entry is served only under the generation it was read in, and a read takes the
  token before it asks the backend, so a read that overlapped a write is never served after it.
  Other machines' writes reach this one only through `sync` (a pull), so they invalidate too.
- **Freshness bound.** An entry is also served only while younger than
  `BATON_TRACKER_CACHE_TTL` seconds (default 60). That bounds what the generation cannot see: a
  write made around the seam (`bd` by hand, `baton:beads`), and answers that move with the clock
  (beads' `ready` hides a deferred task until its date). A backend stamp of the store was measured
  and rejected: on beads a plain `bd show` rewrites the Dolt manifest and grows the journal, so no
  file under the store stays still across a read.
- **Single flight.** Concurrent misses on one key wait for the first reader's answer instead of
  each queueing on the store. The lock is `scripts/lib-lock.sh`, not a bare `mkdir`, which under
  uutils coreutils (Ubuntu 25.10 and later) can succeed for two racers. A dead reader's lock is taken over; a waiter gives up after
  `BATON_TRACKER_CACHE_WAIT` seconds (default 120) and reads the backend itself.
- **Bypass.** `--fresh` reads the backend and refreshes the entry. `BATON_TRACKER_CACHE=off` reads
  the backend and leaves the cache alone (tests that edit a stub tracker around the seam).

Measured on this machine's jbh tracker (bd 1.3.1, store kept up by upkeep), eight parallel calls:

| | cache off | cold (just after a write) | warm |
|---|---|---|---|
| `get` of one task | 2.0 s wall, each call 0.6–1.9 s | 0.47 s (one bd process, the rest wait for it) | 0.12 s wall, each 0.07 s |
| `list --status active` (700 KB) | 3.0 s wall, each 0.8–3.0 s | 0.58 s | 0.12 s wall, each 0.07 s |
| `get` of eight different tasks | 2.3 s | 2.2 s (eight misses still queue) | 0.08 s |

A hit runs no backend process at all, so beads' version guard, which exists to stop a too-new bd
from migrating the store, has nothing to guard there.

### beads: which `bd`, and which version

A machine can hold trackers that need **different bd versions**. A newer bd migrates a tracker's
schema on first use, which forks its Dolt history from every writer still on the old version
(the 2026-09-16 incident); an older bd refuses a migrated tracker with `schema version mismatch`.
So every writer of one tracker — every machine and every image — must run the same bd, and a
beads context says which:

```yaml
task_tracking:
  type: beads
  dir: ~/code/indooriq-tracking/.beads
  bd_bin: bd-iq        # default `bd`; a name on PATH or a path
  bd_version: 1.3.1    # the exact version every writer of this tracker runs
```

What the backend does with them:

- **Every invocation runs `bd_bin`** — the verbs, `init`, `bootstrap`, the probe. Never a bare
  `bd`, so a context on `bd-iq` cannot fall through to whatever `bd` is first on PATH.
- **A `bd_bin` newer than `bd_version` is refused** by every verb (exit 1), before it is asked
  anything but its version. Running it *is* the migration, so the check cannot wait for doctor.
  An **older** one is allowed through: the tracker refuses what it cannot read, and a pin ahead of
  the machine is the normal state partway through a bump. Pre-releases sort before their release
  (`1.3.2-rc.1` < `1.3.2`). An unpinned context is not guarded.
- **The version is cached per binary file**, because asking it is a bd process of its own and the
  guard runs on every verb: a loop of tracker calls paid one extra process per call (and every bd
  process takes the embedded Dolt lock, so other readers queued behind them). The cache is
  `${XDG_CACHE_HOME:-~/.cache}/baton/bd-versions`, one line per binary, keyed on its resolved path
  and the file it resolves to (device:inode, mtime and ctime to the nanosecond, size), so replacing
  or re-pointing the binary is a miss. Only the version is cached, never the verdict: the pin is
  compared on every call, so a too-new binary is refused on a hit as on a miss. A cache that cannot
  be read or written costs the probe, nothing else. `health` always asks the binary itself.
- **`get-many` is one bd process** for any number of tasks: `bd show <id>… --json
  --include-comments` returns every found task with its comment stream, which both the registry
  and the decisions fold from (in chunks of 50 ids). When none of the ids exists bd exits 1 with
  an error object; that is read as `[]`, and any other failure as a failure, never as "not found".
- **`health`** checks: `tool` (installed), `version` (equal to the pin: `fail` either side, `warn`
  when unpinned), `tracker` (a `list --limit 1` that surfaces `schema version mismatch` —
  **skipped** when the binary is newer than the pin, since that probe would be the migration),
  `homebrew` (`warn` if the `beads` formula is installed: it always tracks the latest bd), and
  `duplicates` (`warn` if more than one distinct binary named like `bd_bin` is on PATH, after
  resolving symlinks and repeated PATH entries).
- **`install-tool`** downloads `beads_<v>_<os>_<arch>.tar.gz` from the `gastownhall/beads`
  GitHub release, checks it against that release's `checksums.txt`, checks the extracted binary
  reports `<v>`, and only then installs it as `bd_bin` — at that path if `bd_bin` is one, else
  `~/.local/bin/<bd_bin>`. **Never `brew install beads`**: Homebrew installs the latest.

**Bumping a tracker's bd version is one window for all of its writers.** List them first — this
Mac, other machines, and any container image that runs bd against the tracker. Then, together:
move each writer to the new binary (images: bump and *deploy* the tag), change `bd_version` in the
context, and run `baton:doctor` on each machine. The first new-version write migrates the schema,
and from then on any writer left behind is refused (`schema version mismatch`) — which is the
safe failure, and why the window matters. Never let one machine's doctor fix flow be the bump: a
`version` mismatch on a tracker with other writers is a report, not an install.

### Keeping a tracker in step with its remote

`sync` and `sync-status` are mechanism. The policy — when to call them, and what to say about
the result — lives in one script, `scripts/tracker-sync.sh`, so no skill restates it:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TS="$BATON/scripts/tracker-sync.sh"
[ -x "$TS" ] && "$TS" push        # or: pull | check
```

| mode | who calls it | does |
|---|---|---|
| `push` | **every skill that writes the tracker**, once, after its last write | `sync --push`. Silent on success. A rejected push gets one `sync --pull` (which merges) and one more push — never `--force`. |
| `pull` | `baton:session-start` `align` | `sync --pull`, and prints which remote it pulled from. |
| `check` | `baton:session-start` `align`, after `pull` and `push` | `sync-status`, one line: in sync (exit 0), drift with counts (exit 2), or unknown (exit 3). |

The rules it applies:

- **Opt-out.** `task_tracking.sync: false` in `context.yaml` means the tracker deliberately has
  no remote. Every mode then does nothing and prints nothing. The default is to sync.
- **Verify first.** `remote` is read before anything else. A backend with no remote concept
  (exit 4) is skipped silently. A backend that could have one but has none configured gets a
  **warning** on every call — a push that quietly goes nowhere is how a tracker ends up existing
  on one laptop, with every pull a no-op against an empty remote and nothing saying so.
- **Fail soft.** `pull` and `push` always exit 0; a failure is one line on stderr naming the
  remote and the underlying cause. A tracker write that succeeded locally is not undone, and the
  skill's own work carries on. The next `session-start` retries the push.
- **Drift is checked, not assumed.** `check` runs after `align`'s pull and push, so a push path a
  skill forgot to take still shows up as "N commit(s) not on the remote" at the next session start.

For the beads backend a push is a network round trip to the tracker's git remote — around fifteen
seconds over `git+ssh` — which is why a skill pushes once at the end of its writes, not after
each verb.

### Relaying writes from a session that cannot push

A Claude Code cloud session can push git branches (`refs/heads/*`) and nothing else. The beads
backend syncs through `refs/dolt/data`, so from the cloud its push gets HTTP 403. Its writes still
succeed locally, look like they worked, and vanish with the VM. `scripts/tracker-relay.sh` closes
that gap without any backend knowing about it:

```
  cloud session                                   a machine that can push
  ─────────────                                   ───────────────────────
  tracker.sh <write verb> …                       baton:session-start  align
    ├─ backend applies it locally                   tracker-sync.sh pull
    └─ tracker-relay.sh record                      tracker-relay.sh apply ──┐
         appends one op to relay.jsonl on the          per tracker-relay/* branch:
         branch tracker-relay/<session>                validate → take branch → apply ops
  tracker-sync.sh push                                 through tracker.sh → provenance note
    └─ tracker-relay.sh push ── git push ──────►    tracker-sync.sh push
```

**Relay mode** is on when `CLAUDE_CODE_REMOTE=true`, so a context with no cloud use pays nothing:
no ops are recorded, no relay branch exists, and `apply` finds nothing after one `git ls-remote`.
`BATON_TRACKER_RELAY=on|off` forces it either way. In relay mode:

- The write verbs (`create`, `update`, `claim`, `close`, `reopen`, `label-add`, `label-remove`,
  `link`, `note`, `record-branch`, `update-branch`, `rename-branch`) are **applied locally first**, so reads later
  in the same session see them, and then recorded. A write the backend refuses is not recorded. A
  write that cannot be recorded prints a `WARNING … NOT relayed` line and still exits 0, since the
  verb itself succeeded.
- `update --description-file` is recorded as `--description <text>`, because the path or stdin
  only exists on the VM.
- `create` prints the session's local id as usual. The op stores it with a handle (`relay:<n>`),
  later ops that name the local id are recorded with the handle, and `apply` maps the handle to
  the id the create really gets.
- `tracker-sync.sh push` pushes the relay branch **instead of** the tracker. The tracker push
  could only fail.

**The relay file** is `relay.jsonl` on the branch `tracker-relay/<session>` in the git repo that
holds `task_tracking.dir`. It has one JSON op per line:

```json
{"v":1,"id":"<session>/<n>","ts":"2026-10-14T20:19:56Z","session":"<session>","verb":"create",
 "args":["Fix it","--parent","jbh-1"],"handle":"relay:3","local_id":"jbh-x7q"}
```

The session id comes from `CLAUDE_CODE_REMOTE_SESSION_ID` or `CLAUDE_CODE_SESSION_ID`, or
`BATON_RELAY_SESSION` when set. The branch is written with git plumbing (`hash-object`, `mktree`,
`commit-tree`, and `update-ref` with the old value), so the tracker repo's working tree and
checked-out branch are never touched.

**`apply`** runs in `baton:session-start` `align`, after the tracker pull and before its push. For
each `tracker-relay/*` branch on the tracker repo's remote:

1. **Validate the whole file first.** It came from a VM, so it is data. Every op must be one of
   the verbs above, with only that verb's flags and with values of the right shape: ids, labels,
   the status and edge vocabularies, and text that cannot start with `-`. `--description-file` is
   not allowed, and handles must be defined before they are used. A file that fails any check is
   **malformed**: it is reported and left on its branch for a human, and nothing in it is applied.
2. **Take the branch.** `apply` deletes the branch with `--force-with-lease` on the commit it
   fetched, so two machines cannot both apply it, and a relay that grew meanwhile waits for the
   next run. The fetched copy stays in `refs/baton-relay/pending/<session>` until the relay is
   done, and a run that dies part-way resumes from it.
3. **Apply each op in order through `tracker.sh`.** These ops are skipped with a reason while the
   rest carry on:
   - an op already applied
   - a conflict with the tracker's current state: closing a closed task, reopening an open one,
     claiming a closed task or one someone else holds, adding a label that is already there,
     removing one that is not, or an op on a task (or parent, or link target) that does not exist
   - an op that names the handle of a create that was skipped
   - an op the tracker itself refuses

   Nothing is forced.
4. **Provenance and idempotency are one note.** Each applied op adds a note to its task:
   `Relayed from cloud session <id> (<ts>): <verb> [relay-op:<op id>]`. A relayed `note` carries
   the line in the same write as its text. Before applying an op, `apply` looks for its
   `[relay-op:…]` marker, on the task for most verbs and across `list --status all` for a
   `create`. A second run over the same relay therefore changes nothing. If the process dies
   between an op and its note, the next run's conflict checks catch most repeats. `create`,
   `update` and `link` have no such check.

`apply` prints one line per relay, `tracker relay <session>: N applied, M skipped — <reasons>`,
and nothing when there are none. It always exits 0: a bad relay, an unreachable remote or a
missing context is reported and session-start carries on. A session in relay mode never applies
relays, since it could not delete the branches anyway.

### Requests from a session that cannot act

The relay carries a cloud session's tracker *writes*. It can't carry an *action*: the cloud
can't merge a PR, run `baton:finish` or ask a human. So the cloud asks the home machine by
putting a **request label** on the task, plus a note for context. Both are ordinary write verbs,
so they reach home through the relay:

```bash
tracker.sh label-add jbh-x1 home:review-merge
tracker.sh note jbh-x1 "PR is up; CI covers the parser change"
```

The labels are a closed set, and each one maps to a fixed procedure in
`scripts/home-requests.sh`:

| label | procedure |
|---|---|
| `home:review-merge` | Review the task's PR against its acceptance criteria. If it's adequate and the checks are green, merge it (merge commit) and close the task. Otherwise report why. |
| `home:finish` | Create a home-machine worktree for the cloud-built branch, with its identity carrier and registry entry (what `baton:start` would have done), then run `baton:finish` there. |
| `home:needs-decision` | Nothing runs. The task and the tail of its notes are shown to the human. |

Any other `home:*` label is reported and never acted on. `home:` refers to the home session,
the one that runs `baton:session-start`.

**Labels, not instructions.** The home session has the machine's full permissions, and a note can
carry text from anywhere: a PR comment, or an issue the cloud read. So a procedure takes its
inputs only from the task's structured fields and its branch registry, and never reads the notes:

- **The PR comes from the registry.** The task's one live branch entry (status not `merged`,
  `no-change` or `abandoned`) gives the repo and branch, and the PR is
  `forge.sh change-get <branch> --repo <github.owner>/<repo>`. No registry entry, two live entries, or a
  registry `pr` that disagrees with the branch's PR are all a stop, never a guess. The cloud
  side therefore records its branch with `record-branch --repo --branch` before it asks.
- **The gates are baton:finish's.** `check` decides, and `merge` decides again before it merges.
  Merge with no prompt only when the task is `autonomous-safe` and every check is green. If it
  isn't autonomous-safe, merge only with `--confirmed`, after a human said yes. A red check, a
  draft, a conflict or a closed PR is a stop that `--confirmed` doesn't override. Pending checks,
  an unknown mergeable state or an unreachable GitHub are a *wait*: the label stays, and the next
  session-start looks again.
- **What was reviewed is what merges.** `merge --head <sha>` merges with `--match-head-commit`,
  so a push after the review can't land unreviewed.
- **Resolving is one note and one label removal.** The note is
  `Home request <label>: <outcome> — <summary> [home-request:<label>]`, then the label is removed.
  A re-run finds nothing, and `resolve` on a task without the label is a no-op.

`home-requests.sh scan` lists the open tasks carrying `home:*` labels, and session-start's
`align` runs it right after `tracker-relay.sh apply`. The scan includes the tail of each task's
notes, for the human-facing summary only. `baton:requests` does the handling. It runs in a
background agent, because reviewing a diff takes minutes and session-start must never block on
it. The agent can merge an autonomous-safe green PR. Anything that needs a yes comes back to the
calling session. A session in relay mode isn't home: `scan` prints nothing there, and the
writing verbs refuse.

`scripts/test-home-requests.sh` covers each gate. It also runs the procedure on a task whose note
carries shell commands, extra flags and a different PR's URL, and fails if anything that runs
differs from the same task with no note.

## Shapes crossing the seam

### Task object

Every backend normalizes to this. Fields it cannot supply are `null` (or `[]`); a caller must
tolerate that rather than assume a backend is beads.

```json
{
  "id": "jbh-sh5.2",
  "title": "…",
  "description": "…",
  "acceptance_criteria": "…",
  "notes": "…",
  "status": "in_progress",
  "priority": 2,
  "type": "task",
  "assignee": "…",
  "labels": ["architecture", "baton"],
  "parent": "jbh-sh5",
  "external_ref": null,
  "created_at": "2026-08-18T18:27:33Z",
  "updated_at": "2026-08-28T18:26:05Z",
  "closed_at": null,
  "close_reason": null,
  "state": {"state": "working", "on": "worker session", "until": null, "why": null,
            "next": null, "by": "…", "at": "2026-08-28T18:26:05Z"}
}
```

**`parent` is the one task directly above this one, or `null`.** A backend reports only that; the
whole chain (parent, grandparent, …) is walked by baton when it writes the state directory
(`state.md`, `tracker.ancestors`), so no backend has to, and no `get` turns into one call per
level.

**`external_ref` is this task's id in an outside tracker that is the official record, or
`null`.** A context that tracks its work in Jira, say, keeps a local task that mirrors the ticket
and records the ticket there (`jira-ABC-123`, or a URL: the value is opaque to baton, and a
context's frontend adapter reads it). Local tasks split under that one carry none of their own:
they inherit it through their ancestors (`state.md`, `tracker.remote`), so the outside tracker
never learns of them. beads maps bd's own `external_ref` field; an empty value reads as `null`. A
backend that *is* the official tracker (a `jira` backend) has no outside ref and emits `null`.

**`state` is the declared state, or `null`** when none was declared. Its `state` names one of the
closed vocabulary in [declared-state.md](./declared-state.md); a stored value that cannot be read,
or names something outside the set, reads as `"unknown"` rather than `null`, so a broken write is
visible. A backend that has no `state` verb emits `null`.

**`status` is a closed vocabulary**: `open`, `in_progress`, `blocked`, `closed`, `unknown`. A
backend maps its own states onto these; anything unrecognized becomes `unknown`, never a silent
`open`. (`unknown` matters: `cleanup-verdict.sh` treats "the lookup failed" and "the task is
open" completely differently, and collapsing them is how a lookup failure turns into a wrong
verdict.)

**Map every state the backend actually has, and only then fall through to `unknown`.** The two
rules pull in opposite directions and both are load-bearing. `unknown` does not mean "some other
state" to a caller — it means *the lookup itself failed*, and `cleanup-verdict.sh` prints
"[bead lookup FAILED — state unknown]" for it. So a state the backend genuinely has, left
unmapped, is reported to the user as a broken tracker on every `baton:cleanup-worktrees` and
`baton:status` run. beads shipped with exactly that gap: bd 1.1.0 has `deferred`, `pinned` and
`hooked` alongside the four obvious ones, and all three fell through. They now map to `open` —
non-terminal, honest, and fail-safe, since an open task blocks a worktree removal. When adding a
backend, get its real vocabulary from the tool (`bd list --status <bogus>` prints bd's) rather
than from the states you happen to have seen.

**`get` returns a bare object, never an array.** `bd show --json` emits a single-element array,
and three separate call sites had to carry a `if type=="array" then .[0] else . end` guard —
one of which was written *after* a bare `.status` silently produced an empty result on every
cleanup run. That normalization now happens once, here.

### Decision object

```json
{
  "id": "d4f2a91",
  "question": "Merge #12 now?",
  "options": ["merge and finish", "keep open"],
  "recommendation": "2",
  "asked_at": "2026-11-23T14:02:11Z",
  "asked_by": "orchestrator",
  "status": "answered",
  "answer": {"text": "Option 1: merge and finish", "at": "2026-11-23T14:30:05Z", "by": "user"},
  "answered_at": "2026-11-23T14:30:05Z",
  "pending_question": null,
  "replies": [
    {"kind": "question", "text": "what does keep open change?", "at": "…", "by": "user", "via": "fermata"},
    {"kind": "response", "text": "it parks the task", "at": "…", "by": "orchestrator", "via": null},
    {"kind": "answer", "text": "Option 1: merge and finish", "at": "…", "by": "user", "via": "fermata"}
  ],
  "resolved_at": null,
  "resolved_by": null,
  "outcome": null,
  "supersedes": [],
  "superseded_by": null,
  "updated_at": "2026-11-23T14:30:05Z"
}
```

**`status` is a closed vocabulary**: `open` (waiting on the user), `answered` (the user's latest
reply is an answer; waiting on the orchestrator), `resolved`. It is decided by the user's latest
`answer`, `question` or `reopen`: a question or a reopen after an answer puts the decision back
to `open`. `answer` stays the latest answer given even then; `status` says whether it stands.
`pending_question` is that question while no `response` has followed it. `recommendation` is the
string given: a number names an option (1-based), anything else is free text. `by` and `via`
are whatever the writer passed (`null` when nothing was). `supersedes` lists the decisions this one
replaced (`decide --supersedes`, `[]` when none); `superseded_by` is the decision that replaced
this one, set only on one resolved that way.

### Edge object

```json
{"id": "jbh-f5u", "title": "…", "status": "closed", "type": "relates-to", "direction": "down"}
```

`type` is one of `blocks`, `parent-child`, `relates-to`, `discovered-from`. Callers filter:
a **blocker** is a `down` edge of type `blocks` whose `status` is not `closed`; a `parent-child`
edge is hierarchy, not a gate.

**This is the seam's vocabulary, not any backend's, so a backend must TRANSLATE in both
directions.** It is not enough to validate against this list and pass the value through: bd calls
this edge `related`, so the beads backend validating `relates-to` and then handing it to `bd
link` produced a documented, validated verb that could not once have succeeded — while `tracks`
and `related`, which bd does support, were refused on the way in. On the read side, a backend
edge type the seam has no name for reads as `relates-to`: the seam's "there is an edge, but not a
structural one", which no caller acts on. That catch-all is deliberate for edge *type* and is the
opposite of the rule for `status` — an unrecognized status must never be guessed, because callers
branch on it, whereas an unrecognized edge type only ever needs to not masquerade as `blocks`.

### Branch entry

```json
{
  "repo": "maestro",
  "branch": "jbh-sh5.2-tracker-branch-registry",
  "worktree": "/Users/jh/code/maestro-worktrees/jbh-sh5.2-tracker-branch-registry",
  "created": "2026-08-28T18:26:05Z",
  "status": "merged",
  "pr": "16",
  "ready": "yes",
  "keep_task_open": "yes",
  "waiting_on": "a 7-day check of the nightly backup",
  "until": "2026-09-05",
  "no_pr_needed": "no",
  "updated": "2026-08-29T10:02:11Z",
  "revisions": 3,
  "previous_branches": ["jbh-sh5.2-registry"]
}
```

`previous_branches` is there only for a branch that was renamed (`rename-branch`): its earlier
names, oldest first. Every other field reads as if the branch had always had its current name.

`status` moves `open` → `pr-open` → `merged` | `no-change` | `abandoned`. `no-change` is the
shape `no-pr-needed` names: work that deliberately landed outside the repo.

A **review entry** (a worktree on somebody else's PR, from `baton:start --review`) also carries
`kind: "review"`, `pr` (the number) and `pr_url`, written right after `record-branch`. Every
later step reads the PR from here (or the carrier's `REVIEW_PR`) and never from the branch name.
Its status goes `open` → `reviewed` when the reviewer closes it, whatever became of the PR, and
`baton:finish` records `review_state` (our latest effective review: `APPROVED`,
`CHANGES_REQUESTED`, `DISMISSED`, `COMMENTED`, `NONE` or `unknown`) for information only. When a
re-review takes over a closed review's clean worktree (`baton:start --review`, R4), the old
leaf's entry gets an empty `worktree` and `note: "worktree handed to <new leaf>"`. An entry with
no `kind` is an ordinary task.

**`repo` is the member repo's name — its directory basename (`maestro`), never a path.** The
registry is shared through the tracker, and a path is only meaningful on the machine that wrote
it; the name is what tells two same-named branches in different repos apart on any machine.
Writers pass the name (`baton:start` does; `update-branch` names no repo at all and so inherits
it). Readers hold the *path* — it is what `git -C` and `merge-state.sh --repo` take — and must
not compare it to the entry directly: `scripts/branch-readiness.sh` is the one reader, and it
reduces both sides to the name, so an entry that was written with a path still matches. This
paragraph exists because the two readers used to be a pasted jq expression comparing the stored
name to the held path — never matching, and silently falling through to the task-label fallback
for every worktree started since 0.8.0 (`jbh-7xb8`).

`ready`, `keep_task_open` and `no_pr_needed` are the **branch-scoped** counterparts of the three
bead labels `baton:cleanup-worktrees` reads. That is the point of recording them here — see
"Why the registry is per-branch" below.

**`waiting_on` and `until` say why a parked task is open.** `baton:finish` writes them with
`keep_task_open=yes`: `waiting_on` is a short phrase naming what has to happen before the task
can close (required whenever finish parks a task), and `until` is an optional ISO date
(`YYYY-MM-DD`; `update-branch` refuses any other shape, and an empty value clears it). Finish
also appends the note `WAITING (until <date>): <waiting_on>`, so the reason shows wherever notes
are read. `scripts/parked.sh` is the one reader: it picks the parked entry, renders "waiting on
X (until D)", and calls the task **overdue** once `until` is before today. `baton:status` and
the session-start `status` step report that. Neither field affects a cleanup verdict.

`updated` and `revisions` are computed by the fold, not written by a caller.

**`record-branch` starts a new epoch; `update-branch` does not.** A `record-branch` entry carries
an internal `new: true` marker, and the fold discards everything before the last one in its
repo+branch group instead of overlaying onto it. Without that, re-recording a branch name a
previous worktree already used inherited that worktree's terminal fields — `ready`,
`keep_task_open`, `no_pr_needed`, `pr` — onto a live worktree. `ready` plus `keep_task_open` is
precisely what `baton:cleanup-worktrees` removes a worktree on with no prompt, so the inherited
pair could delete live work while the reason line claimed the readiness had been recorded against
*this* branch. It is reachable without anyone doing anything unusual: the slug comes from the
bead's own title, so a second worktree for the same still-open leaf plausibly regenerates the
same branch name, and a `naming.branch` template with no slug component makes it certain.

An epoch marker rather than having `record-branch` write a reset for each field: a reset list has
to be updated every time a field is added here, and the cost of forgetting is a stale terminal
flag on a live worktree — silent, and wrong in the one direction that destroys work. A stream
with no marker at all (entries written before 0.8.0, or by a backend that predates it) folds
whole, exactly as before.

**Readiness is absent until something records it.** `record-branch` writes `repo`, `branch`,
`worktree`, `created` and `status` and none of the three readiness fields, so *an entry existing*
and *readiness having been recorded for this branch* are different questions. Readers must test
the fields, not the entry — `baton:cleanup-worktrees` and `baton:status` both do — or the
task-label fallback becomes unreachable for every worktree baton has created since 0.8.0.

## Labels baton reads

A few labels carry meaning for baton's own skills. They are reserved: a context should not use them
for anything else.

| label | set by | means |
|---|---|---|
| `ready-for-worktree-delete` | `baton:finish` | this worktree's work is done; cleanup may remove it |
| `keep-task-open` | `baton:finish` | open on purpose; relaxes cleanup's `closed` check |
| `no-pr-needed` | `baton:finish` | nothing to merge, by assertion; relaxes the merge check while git agrees |
| `needs-decision` | `decide`; removed by `resolve` | the task has an unresolved decision. An index for readers, kept by the verbs — see "Decisions" |
| `autonomous-safe` | a human, with a provenance note | skip the human gates at PR, merge and cleanup |
| `pr-review` | `baton:start --review` | a review of somebody else's PR. `baton:pr` refuses it, `baton:finish` closes it on the reviewer's word, cleanup judges it by unpushed work of ours, `home:review-merge` never merges it, and while the review is still waiting on the user it ranks first (below). Spelled `pr-review`, not `review`, so it cannot collide with an ordinary "review" label |
| `repo-<name>` | the user, or `baton:start --review` | routes the task to member repo `<name>` |
| `home:*` | a cloud session | a request for the home machine; see "Requests from a session that cannot act" above |

## Ranking: review tasks waiting on you

Wherever baton ranks tasks — `baton:task-list`, session-start's `status`, and `state.sh refresh` — an open
`pr-review` task whose review is still waiting on the user sorts **above everything else**. Being
asked to review somebody else's work blocks them, so it outranks our own.

The rule lives in one place, `scripts/pr-review.sh rank`, and every baton listing pipes its task array
through it rather than deciding for itself. A frontend such as fermata never runs it: `state.sh
refresh` runs it over the `pr-review` tasks and writes the verdict into each task file's `review`
part ([state.md](./state.md), "`review`"), which the frontend sorts on. A baton listing does it like this:

```bash
"$TRK" list --status in_progress | "$BATON/scripts/pr-review.sh" rank
```

It re-emits the same array with the waiting reviews first, then the reviews whose state is
unknown, then everything else (the input order is kept within each), and adds `review_pending`
(`yes`/`unknown`/`no`) to every task and `review_why` to each `pr-review` one, with the facts it
read when the PR could be read: `review_state`, `review_pushed_since` and `review_author`.
Waiting means: the leaf is open, its PR is open, and the user is in the PR's `reviewRequests`,
has submitted no review on it yet, or reviewed a commit that is no longer the PR's head (the
author pushed since). Once the review is submitted, the PR merges or closes, or the leaf is
closed, the task drops back into the normal order — until a re-request or a push puts it back. A PR that cannot be read (gh missing, offline,
timed out, deleted) is `unknown`, with the reason in `review_why`: it may still be waiting, so it
never reads as `no`, and a listing shows it as "review status unknown" beside the waiting ones.
Each PR read has its own timeout and only a few run at once, so one hanging PR makes only its own
task unknown. The full ladder is in the script's header.

This is a GitHub read, not a tracker field, so it is not part of the task object. The tracker's
own `priority` (`0` for a review leaf) only matters to tools that sort by it.

## The registry is an append-only log, folded on read

`record-branch`, `update-branch` and `rename-branch` all **append**; nothing is ever edited or
deleted.
`list-branches` reads the whole log and folds it: entries are grouped by `repo` + `branch`, and
within a group later entries overlay earlier ones **key by key**, so a partial update touches
only the fields it names.

This is not an implementation detail to route around — it is forced by the substrate. Every
backend on the table stores this in a comment stream (beads comments, Jira comments, GitHub issue
comments), and comment streams are append-only in practice: editing someone else's comment is
either unavailable, or a permission a workflow tool should not need. Designing the fold into the
interface means no backend has to fake mutation.

It pays for itself twice. The log *is* the provenance record — "this bead had three branches over
its life across PRs #176/#177/#178" is reconstructable, which was the original complaint. And an
interrupted session can only ever leave a stale entry, never a half-written one.

`update-branch` matches on the branch name alone. If a task has entries for the same branch name
in two different repos, pass `--repo <name>` to disambiguate (the same name `record-branch`
stored, never a path); without it the update applies to every matching entry, which is the
right answer for the overwhelmingly common one-repo case. `baton:pr` and `baton:finish` never
pass it, so their entries inherit the repo `baton:start` recorded.

**A rename is an event in the log, not an edit.** Because `branch` is the group key, an
`update-branch … branch=<new>` could only ever start a second, orphan group — so it is refused.
`rename-branch` appends an entry carrying `renamed_from: <old>`, and the fold, walking the log in
time order, moves every *earlier* entry of `<old>` (in the event's repo, or every repo when it
names none) onto `<new>` before grouping. So the renamed entry keeps its `created`, `worktree`
and every update, later updates by the new name land on it, and renames chain. An entry recorded
under the old name *after* the rename is a new branch that happens to reuse the name, and stays
separate.

### Why the registry is per-branch

`ready-for-worktree-delete`, `keep-task-open` and `no-pr-needed` live on the **task**.
`baton:cleanup-worktrees` documented the consequence as a deferred limitation: one bead can own
several worktrees over its life, and a task-level label is visible from all of them, so a
still-active later worktree gets flagged as an anomaly because of a label an earlier, finished
worktree left behind.

The registry entry is keyed by branch, so those three signals become branch-scoped for free.
Cleanup prefers the registry entry for the branch it is actually looking at and falls back to
task labels only when no entry exists — which is exactly the pre-0.8.0 worktrees that have none.
`cleanup-verdict.sh` reports which of the two answered in `$LABEL_SCOPE`, so a removal is never
silently justified by a label belonging to different work.

The task labels are still written, by `baton:finish`, alongside the registry update. They are
what `baton:whereami` counts to say "3 worktrees are flagged ready for cleanup", and they keep an
older baton (or a hand inspection with `bd label list`) working.

## Who calls what

| caller | verbs |
|---|---|
| `baton:start` | `get`, `children`, `create`, `ready`, `list`, `claim`, `deps`, **`record-branch`**, `state` (`working`); for `--review` also `link` (re-review) and **`update-branch`** (`kind`, `pr`, `pr_url`); `label-add` + `note` only for a user-directed `autonomous-safe` grant; then `tracker-sync.sh push` |
| `baton:resume` | `get`, `state` (`working`, unless the declared state still holds); `label-add` + `note` only for a user-directed `autonomous-safe` grant, then `tracker-sync.sh push` |
| `baton:status` | `get`, `deps`, **`list-branches`** (read-only: never `claim`, `sync`, or any write) — read through `scripts/branch-readiness.sh` |
| `baton:pr` | `get`, **`update-branch`** (`status=pr-open`, `pr=<n>`), `state` (`waiting-on-review`); `label-add` + `note` only for a user-directed `autonomous-safe` grant; then `tracker-sync.sh push` |
| `baton:finish` | `get`, `close`, `label-add`, `state` (`clear` just before `close`, `waiting-until` or `done-pending-cleanup` when the leaf stays open, `waiting-on-action` when a criterion waits on the user), `note` (a user-directed `autonomous-safe` grant only), **`update-branch`** (`status=merged\|no-change\|reviewed`, `ready=yes`, `review_state`, …), **`list-branches`** (a review's `pr_url`); then `tracker-sync.sh push` |
| `baton:cleanup-worktrees` | `get`, **`list-branches`** — read through `scripts/branch-readiness.sh` |
| `baton:split` | `get`, `create`, `link`, `update`, `label-add`, `note`; then `tracker-sync.sh push` |
| `baton:task-add` | `create`, `note` (the `autonomous-safe` provenance note); then `tracker-sync.sh push` |
| `baton:task-list` | `ready`, `list`, `children` |
| `baton:whereami` | `list --label ready-for-worktree-delete` |
| `baton:session-start` | `list`, `ready`; `tracker-sync.sh pull`, `push`, `check` (→ `remote`, `sync`, `sync-status`); `tracker-relay.sh apply` (→ `get`, `list`, and the relayed write verbs); `home-requests.sh scan` (→ `list`) |
| `baton:requests` | through `home-requests.sh`: `get`, `list`, `list-branches`, `note`, `label-remove`, `close`, `update-branch`, `record-branch`, `claim`; then `tracker-sync.sh push` |
| `baton:configure` | `init`, `bootstrap`; then `tracker-sync.sh push` |
| `baton:doctor` | `capabilities`, `health`; `install-tool` only on the user's yes |
| `scripts/tracker.sh` itself | `upkeep --if-due --settle`, detached, after a successful write verb or `sync`; answers read verbs from its read cache ("Keeping the store fast") |
| `scripts/state.sh refresh` (after `tracker-sync.sh pull`, each sweep, a stale session hook, a frontend's refresh) | `list --status active`, `whoami`, `get`, `decisions --all`, `list-branches` (read-only: never `sync` or any write; it writes only the state directory). It also runs `pr-review.sh rank` over the `pr-review` tasks |
| `baton-hook session-start` | `get` |
| `scripts/frontend.sh` (`frontend.md`) | through `state.sh refresh` for `refresh`; `reply` (input on a decision) or `note` (any other input) only when the user sends input; `decide --id … --by session` and `resolve` for a question a task session asks in its own pane (`AskUserQuestion`), so one open there is a decision here too, resolved when the session moves past it |
| fermata (`../fermata`) and any other frontend | **none.** It reads the state directory (`state.md`) and calls `frontend.sh` for everything else; a test fails the build if its source runs `tracker.sh`, `forge.sh`, `bd` or `gh` |
| the orchestrator (`orchestrator-replies.md`, per-context guidance) | `decide` to ask the user, `reply --kind response` to answer their question (`--kind reopen` for an answer that did not address it, `--kind answer` for an answer given in the chat), `resolve` once it has acted |

`baton:beads` is the exception and is *supposed* to be: it is the beads backend's own audit
skill, so it runs `bd` directly and says so. A second backend would get its own equivalent.

## Writing a backend

Drop an executable `scripts/tracker/<type>.sh`, add `<type>` to `task_tracking.type`'s enum in
`references/context.schema.json`, and implement the verbs. Rules:

1. **Normalize on the way out.** The task object above, with the closed `status` vocabulary. A
   caller must never need to know which backend answered.
2. **Never invent a status** — but map every state your backend actually has before falling
   through to `unknown`. Get the real list from the tool, not from memory. `unknown` reaches a
   caller as "the lookup failed", so an unmapped-but-real state is reported as a broken tracker.
3. **Translate vocabularies, do not pass them through.** Edge types and statuses are the seam's,
   not your backend's. Validating a value against the seam list and then handing it to the
   backend verbatim is how `link --type relates-to` shipped as a verb that always failed.
4. **`get` exits 3 for a missing id**, not 1, and prints nothing on stdout.
5. **Exit 4 for a verb you do not implement**, and leave it out of `capabilities.verbs`. Do not
   emulate it badly — a caller that can degrade will, and one that cannot should fail loudly.
   The same rule at flag granularity: `update` flags you cannot honour exit 4 *before* anything
   in the call is applied, and stay out of `capabilities.update_fields`.
6. **Source `lib-registry.sh`** if your substrate is a comment stream; it gives you the fold, the
   entry envelope, and the parsing rules, so three backends do not write three folds.
7. **Declare your tools** in `capabilities.tools` so `baton:doctor` checks for them — the ones
   *this context* runs, read from your own keys in `$BATON_TRACKER_CONFIG`. Implement `health`
   if your tool has a version or a tracker it can fail to read; `capabilities`, `health` and
   `install-tool` must all answer with the tool missing.
8. **Refuse to run with no tracker directory**, up front, before any verb — see the exit-status
   note above for why the check cannot live inside the verb.
9. **Guard every `shift 2`.** In a `while [ $# -gt 0 ]` option loop with no `set -e`, bash's
   `shift 2` on a single remaining argument fails and shifts *nothing*, so a flag given no value
   spins forever. These scripts are invoked from LLM-written snippets where an unset variable
   trivially produces that shape (`list --limit $LIMIT`), and a hang is a worse failure than any
   error. `scripts/test-tracker.sh` asserts the exit code under an alarm so a regression fails
   the suite instead of hanging CI.
10. **Implement `get-many`** if your tool can read several tasks, or a task with its comments, in
   one request. It is optional — `tracker.sh` composes it from `get`, `decisions --all` and
   `list-branches` when you exit 4 — but the composition costs a round trip per task per part,
   and `state.sh refresh` calls it for every active task.
11. **Source `lib-state.sh`** for the `state` verb: it owns the vocabulary, the validation and
   the `norm_state` jq definition every task object's `state` goes through. Store the object
   wherever suits you (beads: issue metadata, which `list` returns); prefer storage `list` can
   return without a call per task, since readers list every active task on each load.
12. Add cases to `scripts/test-tracker.sh`. The dispatch, the normalization and the fold are all
   testable with a stub backend and no network — including the write verbs: the stub must reject
   what the real tool rejects, or a translation bug like the `relates-to` one passes every test.

### On paper: `jira`

Proof the verb set is sufficient without building it.

| verb | mapping |
|---|---|
| `get` | `GET /rest/api/3/issue/{key}` → `fields.summary`→`title`, `fields.description`→`description`, `fields.labels`→`labels`, `fields.parent.key`→`parent`. `acceptance_criteria` is a custom field (`customfield_NNNNN`), configured per context. |
| `status` mapping | Jira statuses are per-workflow, so the context configures the map: `To Do`→`open`, `In Progress`→`in_progress`, `Blocked`→`blocked`, anything in the `Done` **status category**→`closed`, else `unknown`. |
| `list` / `ready` | JQL — `project = X AND status = "To Do"`; `ready` is JQL plus a blocked-by-open-issue filter. |
| `create` | `POST /rest/api/3/issue`; `--parent` sets `fields.parent`. `--external-ref` is refused (exit 2): Jira is the official tracker here, so `external_ref` is always `null`. |
| `update --title/--description` | `PUT /rest/api/3/issue/{key}` with `fields.summary` / `fields.description` (ADF). Both are ordinary edits under a normal project role, so `update_fields` lists them. |
| `claim` | `PUT .../assignee` + a transition to In Progress. Two calls behind one verb — exactly why `claim` is a verb rather than two `update`s. |
| `close` | a transition; the reason goes in a comment (Jira has no close-reason field). |
| `label-*` | `PUT /issue/{key}` with `update.labels[].add`/`.remove`. |
| `link` | `POST /rest/api/3/issueLink`, mapping `blocks` to the "Blocks" link type. |
| `deps` | `fields.issuelinks`, split into `down`/`up` by `inwardIssue`/`outwardIssue`. |
| **registry** | `POST /issue/{key}/comment` with the same JSON envelope; `list-branches` reads the comments and calls the shared fold. A custom field would fit a single current branch but not a history, and the history is the point. |
| `state` | an issue property (`PUT /issue/{key}/properties/baton.state`), which search can return with `properties=baton.state`, so `list` stays one call. |
| `sync`, `sync-status` | exit 4 — a REST tracker has no local copy to sync. |
| `init`/`bootstrap` | exit 4 — projects are created by an admin, not by baton. |

Nothing above needs a verb this file does not have, and the two Jira-shaped problems — workflow
statuses and the missing close-reason field — are absorbed by the normalization rules rather than
by new verbs.

### On paper: `github-issues`

`gh issue view --json`, `gh issue create`, `gh issue edit --add-label`, `gh issue comment`,
`gh issue list --json`. `update --title/--description` is `gh issue edit --title/--body`. Registry entries are issue comments, folded by the same helper. `status`
is `open`/`closed` only, so `in_progress` maps from a configured label (`status:in-progress`) —
the same trick baton already uses for `autonomous-safe`. `deps` has no native edge type: task
lists and `Closes #N` cross-references are the substrate, so a first cut may exit 4 for `deps`
and let callers degrade (they already do — a missing blocker list reads as "no blockers known",
not as a failure). `sync`, `sync-status`, `init` and `bootstrap` exit 4.
