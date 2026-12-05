# maestro

Marketplace repo for the Claude Code plugins in this workspace — `baton/` is the main one.
See [README.md](./README.md) for what it is and [baton/README.md](./baton/README.md) for the
workflow it implements.

## Interface first, specifics second

**When adding or changing a feature, define the seam before the implementation.** Settle the
verb set, the data passed across it, and the config extension point first; only then write the
backend that satisfies it.

Building the concrete case first means the abstraction gets reverse-engineered from a single
example — which reliably produces a seam shaped like its only implementation, and a painful
retrofit when the second one arrives. Defining the interface up front is cheap; retrofitting one
is not. **This holds even when only one backend will exist initially** — shipping one
implementation behind a real interface is the goal, not a reason to skip the interface.

Concretely, for this repo: a new capability should land as a documented verb set plus a
provider/dispatch point, with the first backend as one implementation of it — not as direct
calls to a specific tool scattered across skills.

Worked example of getting this wrong, and what it cost: `context.yaml` carried
`task_tracking.type` from the very first version — implying pluggable trackers — while every
skill read only `task_tracking.dir` and hardcoded `bd`. The declared extension point did nothing,
and the count of direct callers kept *growing*, because with no seam to reach for each new skill
added its own calls (`baton:status` did, in 0.7.0). By the time it was fixed in 0.8.0 it was
fourteen skills plus a hook, and the retrofit touched all of them at once.

Two things that retrofit made concrete, both worth remembering. Bugs that belong to a backend
metastasize without a seam: `bd show --json` returns a single-element *array*, and the
`type=="array"` guard every call site needed was missing in one — silently producing an empty
status on every `baton:cleanup-worktrees` run and killing two of its buckets. And a feature can
be blocked outright by the missing seam: the branch registry (`jbh-sh5.2`) is a tracker write, so
building it beads-specifically would have had to be redone for the next backend, which is why the
verb set landed before the first caller.

That seam is now `baton/scripts/tracker.sh` + `baton/scripts/tracker/<type>.sh`, documented in
`baton/references/tracker.md`. **No skill may call `bd`** — the one deliberate exception is
`baton:beads`, which *is* the beads backend's own audit skill.

The same holds for the forge: PRs are read and written through `baton/scripts/forge.sh` +
`baton/scripts/forge/<type>.sh` (`baton/references/forge.md`). **No skill, script or fermata
source may call `gh`** except `forge/github.sh`; `baton/scripts/test-forge.sh` enforces it.

The coding agent has the same shape: `baton/scripts/agent.sh` + `baton/scripts/agent/<type>.sh`,
documented in `baton/references/agent.md`. **No skill, script or hook may run `claude` or
`kiro-cli` directly**; go through `agent.sh` (`launch-argv`, `resume-argv`, `update`,
`freshness`, `sessions`, …). Only that agent's own backend files run its CLI
(`scripts/agent/<type>.sh`, `scripts/sessions/<type>.sh`, `scripts/freshness/<type>.sh`).
`baton/scripts/test-agent-calls.sh` enforces it, fermata's Rust source included: fermata relaunches
through `frontend.sh resume-argv` and reads sessions from baton's state directory, never an
agent's own hooks.

**Baton owns the tracker and the forge; a frontend never touches them.** Only baton reads or writes
them, and it writes everything a frontend shows into the state directory
(`baton/references/state.md`). fermata, and any other frontend, reads only those files and calls
only `baton/scripts/frontend.sh` (`baton/references/frontend.md`) for anything else: a refresh,
input the user typed, the command that reopens a session. It never runs `tracker.sh`, `forge.sh`,
`agent.sh`, `bd` or `gh`. A field a frontend needs and the files lack is added to the state format
and written by baton, never fetched by the frontend.

## Conventions

- **Always use a PR. Never push directly to `main`.** Branch, open a PR, merge it — even for a
  one-line docs change, and even though the early history of this repo was pushed straight to
  `main`. That history is not the convention; this is.
  Work on a branch in a **worktree**, not by checking one out in the primary clone — the primary
  clone stays on `main` so git's "same branch in two worktrees" guard keeps working.
- **Never edit the installed plugin cache** (`~/.claude/plugins/cache/maestro/...`) — that's a
  build artifact. Source of truth is this repo; changes reach a machine via the plugin update
  mechanism described in the README. The same goes for a kiro install
  (`~/.kiro/powers/installed/baton`, `~/.kiro/hooks/baton.json`): `agent.sh --type kiro install`
  rebuilds both from a clone.
- `AGENTS.md` is a symlink to this file, so kiro (which reads `AGENTS.md`, not `CLAUDE.md`) gets
  the same instructions. Edit `CLAUDE.md`.
- **Never `echo` captured JSON into jq** — use `jq ... <<<"$VAR"`. Skill snippets run in the
  user's shell (zsh on macOS), whose `echo` turns `\n` inside JSON strings into raw newlines and
  breaks the parse silently. `baton/scripts/test-json-reemit.sh` enforces it.
- **Never put a flag and its value in one `${V:+…}`** in a skill snippet — write
  `${V:+--flag} ${V:+"$V"}`. zsh doesn't word-split unquoted expansions, so the one-expansion
  form arrives as a single argument. `baton/scripts/test-zsh-word-split.sh` enforces it.
- Plugin behaviour must stay generic. Anything user- or context-specific belongs in a user's own
  config repo (`context.yaml`, `guidance.md`), never here — see **Config-driven, not hardcoded**
  in the README's design principles.
