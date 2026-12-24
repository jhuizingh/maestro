# Declared task state

Every non-closed task can carry **one declared state** from a closed vocabulary. It says what the
task is doing *right now* in terms a person acts on: is it waiting on me, is someone working it,
is it stuck, has it been deliberately set aside. It is written through the tracker seam
(`tracker.sh state`) and read back on every task object, which baton copies into the task's file
in its state directory ([state.md](./state.md)), so a dashboard such as fermata shows it instead
of guessing it.

## Why it exists

Before this, a reader had to infer where a task stood from scattered, hand-kept signals: tracker
status `in_progress`, a `needs-decision` label, the order of DECISION/ANSWER notes, a description
prefix like `WAITING: PAUSED …`, whether a session was live. Each was kept up by a per-context
guidance rule, and each slipped. In one review, 7 of 12 in-progress tasks showed fermata's `idle`
badge, which meant "fermata does not know". An intentionally paused task, a task waiting on
someone else's review and a blocked task all looked identical, and blocked tasks disappeared
entirely because only `in_progress` was loaded.

Declared state makes that data instead of inference. Inference stays, but only as a cross-check
on what was declared (see "Cross-checks" below).

## How it relates to the other "states"

| thing | what it is | who decides |
|---|---|---|
| tracker `status` (`open`, `in_progress`, `blocked`, `closed`, `unknown`) | the coarse lifecycle | the backend's own field |
| **declared state** (this file) | where a not-closed task stands, in one word, with its reason | whoever is driving the task, through `tracker.sh state` |
| the workflow state ([`workflow-state.md`](./workflow-state.md): phase, ball, flags) | where the task stands, derived from git, the PR, the tracker and this declared state | computed by `scripts/workflow-state.sh` |

Declared state sits *inside* "not closed". It never changes the tracker status, with the one
exception in "Bookkeeping" below, and closing a task makes its declared state irrelevant. The
seam refuses to write one on a closed task unless the caller forces it ("Closed tasks" below).

## The vocabulary

The set is closed. A name outside it is refused on write and reads back as `unknown`.

| state | means | fields |
|---|---|---|
| `waiting-on-me` | the user has to answer or decide something before this moves | `why` (the question, briefly) |
| `waiting-on-action` | the user has to **do** something before this moves: trigger a job, restart a device, try the preview | **`on`** (the action, as the user should read it) |
| `working` | someone or something is actively on it | `on` (who: a session, a worker, a person), optional |
| `waiting-on-review` | the work is out for somebody else's review | `on` (the PR), optional |
| `blocked` | it cannot move until something outside it happens | **`on`** (what blocks it), optional `until` (when to look again) |
| `paused` | deliberately set aside; not stuck and not forgotten | **`why`**, optional `next` (resume hint) |
| `waiting-until` | nothing to do until a date, then something to check | **`until`**, optional `next` (what to check) |
| `done-pending-cleanup` | the work is finished; only cleanup or a follow-up keeps it open | none |

Bold fields are required for that state. Any state may also carry `why` and `next`.

`waiting-on-me` and `waiting-on-action` differ in what the user owes. A question has options and
an answer, so it is posed with `decide` (`tracker.md`, "Decisions") and the task waits on the
answer. An action has neither: the session has asked the user to go and do something in the world
and will carry on once it is done, so its `on` is that action, worded for the user, and a reader
shows it verbatim ("waiting on you: run the nightly import once, then I check its logs").

`unknown` is not something you set. It is what a reader sees when a stored value cannot be
parsed or names a state outside the set, so a broken or newer write fails toward visible rather
than reading as "no state".

## The verb

```bash
"$TRK" state <id> [-f|--force] <state> [--on <text>] [--until YYYY-MM-DD] [--why <text>] [--next <text>] [--by <who>]
"$TRK" state <id> [-f|--force] clear
```

Prints the stored state object (or `null` for `clear`). The write records **when** (`at`, UTC)
and **who** (`by`: `--by` if given, else the backend's `whoami`). A state replaces the previous
one whole; there is no partial update, because a field from the old state (an `until` from a
`blocked`) silently surviving into the new one (`working`) would be wrong.

Exit status follows the seam: 1 for a refused value (unknown state, missing required field, a
non-ISO `until`), 3 for an unknown id, 4 for a backend without the verb, 5 for a closed task
without `--force`.

### Closed tasks

A write to a closed task is **refused with exit 5** and a warning on stderr, and nothing changes:

```
tracker[beads]: WARNING jbh-2t9p is closed: refused to set its declared state to 'working', and nothing was changed. Pass -f/--force to apply it to the closed task anyway.
```

It refuses rather than applying with a warning because a write that lands after the close is
nearly always a caller running late: a skill step after `close`, a relay replay, a hook. Letting
it through would put a live-looking state (`working`, `waiting-on-review`) back on a finished
task. The distinct exit status lets a caller tell this from a bad value and decide for itself.

`-f`/`--force` (anywhere after the id) applies the write anyway. Use it to settle a closed task
that still carries a stale state, typically `"$TRK" state <id> clear --force`. A forced write
never reopens the task and never claims it; the claim in "Bookkeeping" applies only to an open
task. A value-taking option keeps its value, so `--why -f` is a reason, not a force.

The usual way to avoid needing it: **clear the state before closing**. `baton:finish` does
(`state clear`, then `close`), so a merged and closed task never keeps `waiting-on-review`.

## Bookkeeping

Setting a state does the tracker housekeeping that used to be a guidance rule:

- **`waiting-on-me` and `waiting-on-action` claim an open task**, so a question or an action
  cannot sit on an unassigned `open` task nobody is listing.
- **Leaving `waiting-on-me` removes `needs-decision`.** Moving to any other state (or `clear`)
  means the question was settled; the label must not linger and keep the task in "needs you".
  The exception is a decision with an id (`decide`, see `tracker.md`) that is still unresolved:
  only `resolve` settles one of those, and the label stays until the last one is resolved.

The state is written first. If a bookkeeping step then fails, the verb exits 1 saying which step,
and the state stays set.

## Keeping it current

A declared state is only worth reading if it moves when the task does. Whoever drives the task
writes the new state **at the step that changes it**, not later:

| when | declare |
|---|---|
| the session stops for the user to do something | `waiting-on-action --on "<the action>"` |
| the session asks the user a question | `waiting-on-me --why "<the question>"`, which `tracker.sh ask` declares with the decision |
| the user did the action, or answered and the session carries on | `working` |
| a PR opens | `waiting-on-review --on <PR>` (`baton:pr`) |
| the PR merged and the task is not closing in the same turn (a post-deploy check, a follow-up) | the state that is true now: `waiting-on-action` for a check the user must trigger, `working` for one the session runs, `waiting-until` for a dated one |
| the work is done but the task stays open | `waiting-until` or `done-pending-cleanup` (`baton:finish`) |
| the task closes | `clear`, just before the `close` (`baton:finish`) |

**A merged PR must not leave `waiting-on-review` behind.** The reader's cross-check catches it
(`state stale`, below), but the session that merged knows first and says so.

### The turn-end marker

What a session declared is a claim; whether it declared anything *this turn* is a fact baton can
record. At every turn end the session hook compares the
task's declared state (the task file's `tracker.state.at`) with when the turn began (the session's
`turn_started_at`, its last prompt) and writes the session file's `declared_state`
([state.md](./state.md), sessions):

| `declared_state` | means |
|---|---|
| `current` | a state was declared during this turn, or the turn ended with a question that baton is recording itself (below) |
| `stale` | the declared state is older than this turn (or its time can't be read) |
| `none` | the task has no declared state |

It is null while a turn runs and for a home session. The hook does not guess what a message means.
It knows one thing: a question in baton's exact format, ending `Reply with a number, or your own
answer.` When the session recorded none that turn, the hook records it with `tracker.sh ask`, which
declares `waiting-on-me` ([asking-questions.md](./asking-questions.md), "When a question was not
recorded"). Any other turn with no declared state, even one whose last message asks something in
its own words, reads `stale` or `none`, and a reader shows that plainly ("idle, state not declared
this turn") beside the declared state. A session that ends a turn
waiting on the user (an answer, an action, a review) should therefore declare that state in the
turn, even when it is unchanged.

The marker only records; it never blocks a turn or prompts the session. A hook that goes further
and has the session declare why it stopped would write through the same `tracker.sh state` verb,
so the marker reads `current` for it with no change here.

## On every task object

`get` and `list` add a `state` field: `null` when none was declared, else

```json
{"state": "blocked", "on": "Security sign-off", "until": "2026-12-01",
 "why": null, "next": null, "by": "Pat Doe", "at": "2026-11-23T14:02:11Z"}
```

Fields not given are `null`. `list --status active` returns every non-closed task (any backend
state that is not terminal), unlimited unless `--limit` is given; it is how a reader finds blocked
and stateless tasks, not just `in_progress` ones.

## Cross-checks a reader should run

A declared state is a claim. A reader with the world's facts in hand should check it, and show
the mismatch beside it rather than replace it:

| shown as | when |
|---|---|
| **not declared this turn** | an idle worker session's `declared_state` is `stale` or `none` (the turn-end marker above) |
| **stalled** | declared `working`, but no live worker or session and no change on the task for a few hours |
| **state stale** | declared `waiting-on-review`, but the PR has merged, closed or been approved |
| **overdue** | an `until` (on `blocked` or `waiting-until`) has passed |
| **unknown** | a task that is in progress (or waiting on a decision) has never had a state declared; counted, never shown as quiet "idle" |

`paused` never ages into stalled; that is the point of saying it.

The workflow state model runs them as flags (`stalled`, `declared-stale`, `overdue`), with the
declared state as an input to the ball ([`workflow-state.md`](./workflow-state.md)). fermata runs
them on screen. `scripts/sweep-check.sh` prints the stalled, overdue and unknown ones,
one line each ([`sweep.md`](./sweep.md)).

World facts may outrank the declared state for display (a failing CI run on a
`waiting-on-review` task) as long as both are shown: `waiting-on-review · CI failing`.

## Who writes it

| caller | sets |
|---|---|
| `baton:start` | `working` when it hands off a leaf |
| `baton:resume` | `working` when it picks the task up, unless the declared state still holds (an open PR's `waiting-on-review`, `blocked`, `waiting-until`, or something the user still owes) |
| `baton:pr` | `waiting-on-review --on <PR>` once the PR exists |
| `baton:finish` | `clear` just before it closes the leaf; `waiting-on-action --on <action>` when a criterion waits on the user doing something; when the leaf is left open on purpose: `waiting-until --until <date>` if it waits on a date, else `done-pending-cleanup` |
| an orchestrator or worker session | anything else, as the task moves ("Keeping it current" above: `waiting-on-me` when it asks the user, `waiting-on-action` when it needs the user to do something, `working` when it carries on, `paused`, `blocked`, `waiting-until`) |

Each skill write is best-effort: a failed write is reported and the skill carries on, because a
missing state degrades to `unknown` in the reader, which is visible. A backend without the verb
(exit 4) is skipped silently — every task there reads `unknown` anyway, so a message on every
start or PR would only repeat it.

## Backends

The vocabulary, validation and stored shape live once in `scripts/tracker/lib-state.sh`; a
backend sources it, stores the object however suits it, and emits `state` on every task through
the shared `norm_state` jq definition. beads keeps it in issue metadata under `baton_state`, which
comes back on `list` with no per-task call. A comment-stream backend (jira, github-issues) would
store it the same way the branch registry does, as an appended `{"baton":"state",…}` entry folded
to the latest, or in a custom field.
