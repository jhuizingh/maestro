# Asking the user a question

How any baton session asks the user something: a task's worker session, the context's home
(orchestrator) session, or a skill running in either. Baton ships this, so no context repeats it in
its `guidance.md`: baton's session-start hook (`baton-hook session-start`) tells every baton session at start, and again
after a resume or a compaction, and points here.

## The rule

**Ask in plain text, as a numbered list. Never open a modal picker** (`AskUserQuestion`, or any
dialog that takes over the input line).

```text
Merge #12 now?

1. Merge and finish (recommended): checks are green and the branch is current.
2. Keep it open: wait for the second review.

Reply with a number, or your own answer.
```

- The question comes first, on its own line.
- One numbered option per line. A short reason may follow the label after a colon.
- Mark the recommendation with `(recommended)` after its label. At most one option has it. With no
  recommendation, mark none.
- The last line is exactly `Reply with a number, or your own answer.`
- Several questions in one turn get one block each, separated by a blank line.
- A yes/no question still gets options (`1. Yes` / `2. No`), so an answer of `1` is unambiguous.

**Why.** fermata types the user's answer into the session's input line. It cannot answer a dialog,
and it holds every answer while one is open, so a session blocked on a picker stays stuck until
someone visits its pane. A plain-text question is answered from anywhere: fermata, the pane, or a
phone. fermata never reads a question out of a last message: an idle session shows up as waiting on
you only through the recorded decision and the declared state (`waiting-on-me`).

## Ask with `ask`

One command records the question and writes the text for you. Run it as the last step of the turn:

```bash
"$TRK" ask <task-id> --question "Merge #12 now?" \
  --option "Merge and finish: checks are green and the branch is current." \
  --option "Keep it open: wait for the second review." --rec 1 --by session
```

It records the decision (so fermata shows it under Decisions and the user can answer without
visiting the pane), declares the task `waiting-on-me`, and prints the block above. **End your
message with the printed text, unchanged**: the footer is the last line. Then stop. The answer
arrives as a message; `ask` does not wait for it.

- **Worker session**: the task is your own leaf (`$LEAF`), `--by session`.
- **Home session**: the task the question is about, `--by orchestrator`. Head the question's section
  with `### <task-id>` as usual ([orchestrator-replies.md](./orchestrator-replies.md)).
- Because the text is printed from what was recorded, `Option 2` means the same thing in both
  places. Don't reword or renumber it. `--rec` is the recommended option's number.
- One `ask` per question. Check `"$TRK" decisions <task-id>` first: an open question does not need
  posing twice.
- **A question that replaces an earlier one closes it.** When the work moves on and a new question
  takes the place of one still open (the design changed, the old options no longer apply), pose
  the new one with `ask … --supersedes <old decision id>` (repeat it for several). The old one is resolved
  as `superseded by <new id>` in the same call. A question that no longer matters and has no
  replacement is resolved with an outcome that says why. Never leave one open that you are not
  waiting on: every reader counts it as the user's.
- A question that is about no task (the home session asking how to file a new one, say) has nothing
  to queue on. Ask it in plain text alone.
- A backend without the decision verbs (`capabilities.decisions` is not `true`, exit 4) gets the
  plain-text question alone.
- If `ask` fails, still ask in plain text, and say that it was not recorded.

`decide` and `state` are the two writes `ask` makes. Use them directly only for what `ask` does not
cover, such as a question with no options to offer.

### When a question was not recorded

A session that writes the block by hand and stops still gets it recorded. When a turn ends, baton's
hook (`baton-hook <agent> event`, Claude Code and kiro alike) looks at the final message for
questions in exactly this format and runs `ask --by turn-end` for each one:

- The footer must be the last line: of the message in a worker session, whose task is its leaf; of
  a `### <task-id>` section in a home session, whose task is the one in the heading. A home
  question under no such heading is recorded nowhere, because nothing says which task it is about.
- Nothing is recorded when the session recorded a decision on the task itself during that turn, or
  an open decision has the same question or the same options.
- It matches the format only. It does not guess whether other text is a question, and it does not
  look at messages from before the hook was installed.

It runs a few seconds after the turn ends, in the background, so it never delays the session. What
it did goes to `~/.local/state/baton/hook/asks.log` (under `$XDG_STATE_HOME` when that is set).
This is a safety net. The session doesn't learn the decision's id from it, so use `ask`.

## Asking the user to do something

When the session stops because the user has to **do** something before it can go on (trigger
the job whose logs it needs, restart a device, try a preview), that is not a question: there
are no options and no decision. Say what to do in plain text, and declare it in the same turn:

```bash
"$TRK" state <task-id> waiting-on-action --on "run the nightly import once, then I check its logs" --by session
```

`--on` is the action as the user should read it; a reader shows it verbatim ("waiting on you: …").
When the user says it's done, declare `working` and carry on. A question that comes with the
action ("which room?") is still asked with `ask`, as above.

## Reading the answer

Accept any of these as the answer:

| the reply | means |
|---|---|
| `2` | option 2 |
| `Option 2: Keep it open` | option 2. fermata sends this form when the user picks an option there |
| `[fermata <task> <decision> answer] Option 2: …` | option 2 on decision `<decision>`, from fermata. It reaches a task's own session as well as the home session, so the id says which question it answers when several are open |
| anything else | the user's own answer. Act on what it says; it need not match an option |

A reply ending in `?`, or `[fermata <task> <decision> question] …`, is a question about the
decision, not an answer. Answer it and leave the decision open. When it came from fermata, also
record your answer on the decision:
`"$TRK" reply <task-id> <decision-id> --kind response --text "<your reply>"`.

fermata records the user's input on the decision itself before typing it, so a framed message needs
no `reply` from you. Input that replies to no decision arrives in a task's own session as typed,
without a prefix.

Once you have acted on the answer, close the decision:

```bash
"$TRK" resolve <task-id> <decision-id> --outcome "<what you did>"
```

and move the declared state on (`working`, or whatever the task now waits on): leaving
`waiting-on-me` behind after the answer is in tells every reader the user still owes something.

### Answered in the pane

If the answer came in the pane rather than through fermata, record it first, so the task carries
it: `"$TRK" reply <task-id> <decision-id> --kind answer --by user --text "<the answer>"`, and then
resolve it as above once you have acted. This is the case that gets missed: an answer typed in the
pane reaches the session, but nothing reaches the tracker unless the session writes it, so the
decision stays `open` and every reader shows it as still waiting on the user.

So a worker is reminded. With every prompt the user types into a task's session, baton's hook
(`baton-hook <agent> event`) lists the task's unresolved decisions, with their ids, when it has any,
and asks the session to record and resolve the ones that prompt answers. A message that answers
none of them needs nothing; the reminder costs one short block of context.

If an `answer` does not address the question at all (text meant for something else, typed into
the decision), do not resolve it: the question still stands. Send it back to the user with
`"$TRK" reply <task-id> <decision-id> --kind reopen --text "<why>"`, which returns it to `open`.

## What is not a question

- **Permission prompts and plan approval** are Claude Code's own dialogs, not ours to replace.
  fermata shows them as "open in the pane".
- **A statement of what happens next** ("merging once CI is green") needs no answer, so it gets no
  numbered list and no decision.

## When a picker opens anyway

If a session does open `AskUserQuestion` in a task worktree, fermata mirrors each question as a
decision (`decide --by session`) and resolves it when the session moves past it (fermata's
`DESIGN.md`, "Prompts"). That is a safety net, not the path: a home session's pickers are not
mirrored, because a home session has no single task to put them on.
