# baton-state

baton's state directory as a Rust library: the types, the atomic writer and the reader shared by
[`baton-hook`](../baton-hook) (which writes the directory) and [fermata](../fermata) (which reads
it). It is a library only, with no binary, and is not published.

**The contract is [`baton/references/state.md`](../baton/references/state.md), and it wins.** This
crate is its Rust form; where the two differ, the file is right, and a change to either is made to
both in one change. Non-Rust readers go by the file alone.

| Module | Holds |
|---|---|
| `model` | the task, session and event shapes; each keeps the fields it doesn't know, so a write never drops a newer writer's field |
| `observed` | the parts copied from the tracker and the forge (a task's `tracker` record, its `decisions` and `branches` with each change request) and the context summary `context.json`, each with its `observed_at`; built from the seams' own JSON (`tracker.sh get`, `decisions --all`, `list-branches`, `whoami`, `forge.sh change-get`) |
| `paths` | where the directory is (`${XDG_STATE_HOME:-~/.local/state}/baton/contexts`) and how ids become file names |
| `read` | the reader: snapshots, `context.json`, event logs read incrementally from an offset, and the live sessions across contexts. Files of an older schema are skipped quietly. Readers never lock or write |
| `Store` | the writer for one context: snapshots rewritten under a lock, atomically and only when something a reader shows changed (the stamps, `observed_at` included, coalesce to once a minute); events appended one line per write; older-schema files replaced or pruned, and tasks that stopped being active dropped |
| `workflow` | the workflow state model's derivation ([`workflow-state.md`](../baton/references/workflow-state.md)): phase, ball and flags from facts the caller gathered, as a pure function |
| `text` | free text as the contract stores it: capped at 16 KiB, with a `<field>_truncated` marker |

It is a member of the Cargo workspace at the repo root:

```bash
cargo test -p baton-state
```
