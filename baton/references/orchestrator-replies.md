# Orchestrator replies

How the orchestrator (a context's home session) words its replies so that a reader can tell which
task each part is about. One orchestrator session carries every task in the context, so without a
convention its transcript is one interleaved conversation. With it, a reader such as fermata can
show each task its own part (fermata's Conversation view).

Baton ships this, so no context repeats it in its `guidance.md`:
baton's session-start hook (`baton-hook session-start`) tells every home session, at start and again after a resume or a
compaction, and points here. A home session is one whose directory is the context's workspace or
its `home` (or a directory inside it, in the same git repository), and is not a linked worktree.

## Sections

**Head each part of a reply that is about a task with `### <task-id>`**, whenever the turn was not
started by a message that names that one task. A sweep over several tasks, a worker's report that
just arrived, and a reply that strays to a second task all get headings:

```markdown
### ctx-3
CI is green; merging.

### ctx-7
Still waiting on review.
```

- The heading is exactly level 3, outside code fences, and opens with the id. A title may follow
  the id after a colon or a dash (`### ctx-3: deploy fix`); several ids may share one section
  (`### ctx-3, ctx-7`).
- A section runs to the next level 1–3 heading. Sub-headings inside it are level 4 or deeper.
- Use the tracker id. The ticket key is accepted too.
- A reply to one `[fermata <task-id>] …` message needs no heading: the message says which task it
  is about. Text outside every section belongs to the tasks the prompt named.

## Asking the user

**Ask with `tracker.sh ask`, and end the task's `### <task-id>` section with the numbered text it
prints. Never open a modal picker.** The format and the reasons are in
[asking-questions.md](./asking-questions.md); it applies to worker sessions too. Never write a
question as a free-text note (`note "DECISION …"`), and do not add or remove `needs-decision` by
hand: the verbs keep it.

```bash
"$TRK" ask <task-id> --question "Merge #12 now?" --option "merge and finish" --option "keep open" --rec 1 --by orchestrator
"$TRK" decisions <task-id>                                        # what is still unresolved
"$TRK" resolve <task-id> <decision-id> --outcome "merged"         # once acted on, or withdrawn
```

- One `ask` per question. Each has its own id, so several can be open on one task, and
  answering one never hides another.
- Check `decisions` before asking again: an open question does not need posing twice.
- A question that replaces one still open is asked with `--supersedes <old decision-id>`, which
  resolves the old one as superseded; nothing you are no longer waiting on stays open.
- When the user answers in the chat rather than through fermata, record it on that decision:
  `"$TRK" reply <task-id> <decision-id> --kind answer --by user --text "<the answer>"`.
- A `DECISION (…)` note already on a task is the old form. Answer it with a note that names it by
  its stamp, `ANSWER (user, re 19:11Z): …`, so that no other question is closed.
- Only a backend without these verbs (`capabilities.decisions` is not `true`) still needs notes.

## Messages from fermata

Input typed into fermata arrives as `[fermata <task-id>] text`, or, for input on a decision, as
`[fermata <task-id> <decision-id> <kind>] text` (`kind` is `answer` or `question`). Messages typed
while a turn runs can arrive merged; each marker starts a new message.

When you answer a `question`, also record the reply on the decision, so it is on the task and not
only in the transcript:

```bash
"$TRK" reply <task-id> <decision-id> --kind response --text "<your reply>"
```

An `answer` is acted on and then resolved (`tracker.md`, "Decisions").

An `answer` that does not address the question (the user typed something meant for elsewhere
into the decision's reply box) is not resolved and not acted on as its answer. Do what the text
asked, if anything, then send the decision back to the user, saying why:

```bash
"$TRK" reply <task-id> <decision-id> --kind reopen --text "<why it did not answer it>"
```

## Declared state

Keep each task's declared state current as it moves, from the home session and from workers
alike: `waiting-on-me` with a question, `waiting-on-action --on "<what to do>"` when the user has
to do something, `working` once they have, and the right state after a merge rather than the
`waiting-on-review` the PR left. The table is in [declared-state.md](./declared-state.md),
"Keeping it current". A worker's session hook records at each turn end whether the turn declared
anything, so a stale state shows as such instead of being read from the message.

## Writing to a task

A turn that writes to a task (a note, its state, a decision, a message to its worker) should say
so in that task's section. A turn that does not shows up on the task as "unattributed activity",
so the write is visible but its reason is one click away in the transcript.
