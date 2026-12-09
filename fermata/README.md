# fermata

A terminal dashboard for one-orchestrator, many-workers work in Claude Code or kiro: every in-flight task,
what is waiting on you, and a place to answer it. See `DESIGN.md`.

## Build and run

fermata is a member of the Cargo workspace at the repo root, so build from there; the binary is in
the root's `target/`.

```bash
cargo build --release -p fermata
target/release/fermata              # TUI
target/release/fermata --dry-run    # TUI; input is logged, never sent or noted
target/release/fermata --context work   # TUI, showing only the context named "work"
target/release/fermata --serve      # TUI, also serving its data and actions over HTTP on loopback
target/release/fermata serve        # the same without the TUI
target/release/fermata --dump       # joined task list as JSON
target/release/fermata --dump --task ctx-123   # one task's detail, timeline and conversation as JSON
target/release/fermata --doctor     # load once, report each source's health; exit 1 if degraded
target/release/fermata --version    # version, git commit and build time
target/release/fermata goto         # jump to the running fermata, or start it in tmux session "fermata"
target/release/fermata cleanup      # sync mirrored prompts, prune old delivery and turn records (--dry-run to preview)
target/release/fermata prompts sync # sync mirrored prompts with the tracker (through baton) only
target/release/fermata snapshot save|restore|list   # save running sessions; relaunch them later
```

For a tmux key that jumps to fermata: `bind-key C-g run-shell 'fermata goto'` (use the full path
if tmux's `run-shell` does not have `~/.cargo/bin` on its `PATH`).

Requires baton (located like baton's own scripts do) and `tmux` on PATH.

**fermata is a frontend for baton.** Everything it shows (tasks, decisions, branches, PRs and their
checks, sessions, history) comes from baton's state directory, where baton writes the tracker's
and the forge's view of each task with the time it was observed. fermata never calls the tracker
or the forge itself: no `tracker.sh`, `forge.sh`, `bd` or `gh`, and a CI lint keeps it that way.
Anything it does on your behalf goes through baton's frontend command, `frontend.sh`
(`baton/references/frontend.md`): asking for a refresh, recording what you typed, reopening a
session. So fermata keeps working with the tracker unreachable or no network, showing the last
known state and how old it is. The tools baton itself needs (`jq`, `yq`, the tracker's and the
forge's) are baton's requirements, which `baton:doctor` checks.

## Install

fermata is a Rust binary, nothing more: it reads its sessions from baton's state directory and
has no hooks or plugin of its own. On a new machine:

1. **Rust 1.91 or newer** (its dependencies need it; `Cargo.toml` declares it): `brew install rust`, or
   [rustup](https://rustup.rs).
2. **Build and install** from the repo, with no clone needed:

   ```bash
   cargo install --locked --git https://github.com/jhuizingh/maestro fermata
   ```

   That repo is the one canonical source. From a clone of it, `cargo install --locked --path
   fermata` does the same. `--locked` builds
   against the committed `Cargo.lock` (the workspace's, at the repo root). Either way the binary lands in `~/.cargo/bin/fermata`.
3. **Put `~/.cargo/bin` on your `PATH`** if it is not already, e.g. in `~/.zshrc`:
   `export PATH="$HOME/.cargo/bin:$PATH"`.
4. **Runtime dependencies**, which fermata calls but does not bundle:
   - **baton**: the plugin from this marketplace (see the top-level README's Install section),
     with at least one context configured. fermata finds it the same way baton's own scripts do.
   - `tmux` on `PATH`.
5. **Sessions come from baton.** fermata shows the sessions baton's `baton-hook` (at the version
   of your baton plugin) records in baton's state directory, for every agent baton supports. Install
   `baton-hook` as the baton README says; `baton:doctor` offers to. fermata has no hooks of its
   own any more. If you installed the old `fermata` plugin, remove it:
   `claude plugins uninstall fermata@maestro`. See "Sessions: the baton state directory" in
   `DESIGN.md`.
6. **Check it:** `fermata --version` names the commit it was built from, `fermata --doctor`
   reports each source fermata reads (the state directory's tasks and sessions, the ticket
   adapter, tmux, and baton's `frontend.sh` with its interface version) with its last success,
   last error and data age, and `fermata --dump-sessions` prints the
   sessions once one has started with `baton-hook` installed.

**Updating.** Re-run the install command with `--force` (or `git pull` and re-run the `--path`
form). Updating baton does not rebuild fermata, so update both together. fermata checks two
numbers against the baton it finds: the state directory's `schema` (it skips files of a newer
schema and reports them) and `frontend.sh version` at startup (against an interface number it
was not built for it reports an error naming the baton it found and the number it needs, and a
degraded `baton frontend` health row; it still shows the files but calls no other `frontend.sh`
verb: no refresh, no notes, replies or decisions, and no resuming a session).
Within one number, a newer baton only adds fields, which an older fermata ignores. When baton
could not tell who you are on the tracker, fermata shows everyone, saying so in the header.

## Keys

| Where | Keys |
|---|---|
| Everywhere | `t` tasks · `d` decisions · `s` sessions · `H` health (also when the header shows `⚠ N sources degraded`) · `?` help · `R` ask baton to refresh everything · `m` mouse capture (off by default) · `Esc`/`q` back · `q` quit (top views) |
| Tasks, Detail, Decisions, Sessions | `M` all contexts ↔ one context · `C` pick the context · `[`/`]` previous/next context |
| Context picker | `j`/`k` · `Enter` show only that context · `Esc` back |
| Tasks, Detail | `u` mine ↔ everyone. Mine (the default) is tasks assigned to you, unassigned ones, and anything waiting on you; the header says how many it hides |
| Tasks | `j`/`k` move · `Enter` detail · `o` ticket · `e` epic · `p` PR · `c` CI run · `w` go to the pane an answer would be delivered to (the task's session, else the orchestrator) · `W` new tmux window in worktree · `:`/`i` input · `*` pin ticket · `+` pin epic · `r` reload |
| Detail | same open keys · `a`/`:` answer · `Q` ask a question · `A` resend an answer that failed or was not received · `1`-`9` pre-fill option · `j`/`k` timeline · `J`/`K` scroll the highlighted item's full text · `Enter` open item · `v` the task's conversation: its turns, decisions, workers and notes, oldest first · `r` refresh |
| Detail, 140+ columns | the list stays as a left column: `j`/`k` move it and the detail follows · `Tab`/`Enter` focus the timeline · `Tab` back to the list |
| Decisions | `j`/`k` · `1`-`9` pre-fill option · `a` answer · `Q` ask a question · `U` send an answered decision back to open (its answer did not address it) · `Enter` detail, or on a prompt open in a pane, go to that pane |
| Sessions | `Enter` jump · `0`–`9`, `M-a`…`M-z` jump to the row with that key (`M-` needs Option sent as Meta) · `r` quick reply · `e` describe · `x` close (asks: `y` kill claude + pane, `k` claude only) · `X` closed list (`Enter` reopens, asks first) · `B` save snapshot (backup) · `L` restore snapshot (asks first) · `l` session log · `v` transcript · `o` the session's task |
| Tasks, Decisions, Sessions | `/` filter as you type (k9s-style) · `Enter` lock it · `Esc` (typing or locked) back to the whole list |
| Tasks, Decisions | `T` tree ↔ flat: tasks nest under their epics and parent tasks (any depth), decisions under their task · `space` fold or unfold the row under the cursor (`Enter` too, on an epic row) · `z` fold all · `Z` unfold all. A folded row keeps its count of what needs you |
| Tasks, Decisions, Sessions | `S` then a highlighted column letter: sort by that column (the same letter flips it) · `S` `S` back to the default order |
| Viewer | `j`/`k` · `Space`/`b` page · `g`/`G` · `Enter` expand tool call · `/` search · `n`/`N` · `t` the transcript behind the entry |

Input goes to the task's live session pane, else to the orchestrator pane prefixed
`[fermata <id>]`. Input on a decision is prefixed `[fermata <id> <decision> <kind>]` on either
route, so the receiving session knows which question it answers, and is recorded against that
decision with `frontend.sh reply`: as a question when it ends in `?` or was typed after `Q`, which keeps the decision
open, and otherwise as an answer, which shows the decision as answered and waiting on the
orchestrator. Other input is recorded as an `ANSWER (fermata, <ts>, <outcome>, re <key>)` tracker note
(`frontend.sh note`), where `re` names the legacy `DECISION` note it answers, or `none`. A
pane that does not run the session's agent asks for confirmation first, and so does a quick reply to a session
with a dialog open.
A pane with a dialog open is never typed into: the answer is held until the dialog closes. A
kiro session is not typed into while it works either, since kiro would take the text into its
running turn; the answer is held until it is idle.
The task's detail shows what became of each answer, and flags one the session has not received.
What a task session asks in its own pane (a question, a permission or plan dialog, or just waiting
for you) is listed under Decisions with its text. A question (`AskUserQuestion`) in a baton worktree
is also recorded as a decision in the tracker (`frontend.sh decide`), and resolved once the
session moves past it (`frontend.sh resolve`). See "Prompts" in `DESIGN.md`.
Panes are found by the session's agent process, not by the recorded tmux address, which goes
stale as panes move. See "Pane resolution" in `DESIGN.md`.

Environment: `FERMATA_DATA_DIR` (fermata's own files: deliveries, mirrored prompts, turn records,
session names; default `fermata` under the OS data dir, `~/Library/Application Support/fermata`
on macOS), `FERMATA_STATE_DIR` (the `contexts` directory of baton's state directory; default
baton's own, `${XDG_STATE_HOME:-~/.local/state}/baton/contexts`), `FERMATA_SESSION` (the tmux
session `fermata goto` starts fermata in; default `fermata`), `FERMATA_RELAUNCH` (how reopen and
snapshot restore start a session whose tmux session is gone: a command line with `{session}`,
`{worktree}` and `{session_id}`, run through `sh -c`; default a new detached tmux session running
the agent's resume command, from baton's `frontend.sh resume-argv`, which also writes baton's
launch record so an agent that never starts shows as such; a custom command skips that unless it
runs the agent through baton's launch step too), `FERMATA_CACHE_DIR`,
`FERMATA_LOG`.

Every view shows how old its data is. `r` and `R` ask baton for fresher state
(`frontend.sh refresh`, rate-limited) and redraw when the files change; baton also refreshes on
its own after a tracker pull, at session start and on each sweep. While it runs, the TUI or server
syncs mirrored prompts with the tracker (through `frontend.sh`) every minute and prunes old
delivery and turn records. `fermata cleanup` does the same once. A session whose agent is
gone shows as closed with no sweep: baton's state file records its pid.

## Contexts: one or all

Every list shows either **all contexts**, each in its own block under a `── <context> ──`
heading (never interleaved), or **one context** only. `M` switches between the two, `C` picks
the context, and the header always says which you are looking at. In one-context mode the header
adds `+N elsewhere` when tasks in other contexts need you. See "Information architecture" in
`DESIGN.md`.

## Server

`fermata serve`, or the TUI with `--serve`, exposes everything the dashboard shows and does over HTTP,
so another frontend can be built on it. `API.md` is the reference. It listens on 127.0.0.1 only and
every request needs the token in `<data directory>/server.token`. Anyone holding that token can type
into your Claude sessions. `--read-only` refuses every command but refresh.

## Adapters

A context opts into ticket and progress panels with `<workspace>/fermata.yaml` (schema in
`DESIGN.md`). Without one, tasks, PRs, sessions and history still work.
`examples/ticket-info.sh` is a portable starting point for the `info` command: it shows how to
report "not found" versus "source unavailable" and how to stay inside fermata's time budget.
