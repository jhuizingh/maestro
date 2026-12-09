# fermata

Terminal dashboard (Rust, ratatui) and local HTTP API for one-orchestrator, many-workers coding-agent
work (Claude Code, kiro).

## Rules

- **Design doc first.** `DESIGN.md` is the source of truth. Change it before (or with) any behaviour
  change, and keep it accurate as the code evolves.
- **No outward actions.** fermata never pushes, merges, comments, or transitions tickets. It only
  reads baton's state files (and runs a context's own adapter command), relays typed input to
  tmux panes, and has baton record what you typed through `frontend.sh`.
- **fermata is a frontend: it reads baton's state files and calls `scripts/frontend.sh`, nothing
  else** (baton `references/state.md`, `references/frontend.md`). Tasks, decisions, branches, PRs
  and review verdicts come from the task files; never run `tracker.sh`, `forge.sh`,
  `pr-review.sh`, `bd`, `gh` or any other baton script. A field fermata needs that the files lack
  is added to the state format and written by baton. `baton/scripts/test-fermata-frontend.sh`
  enforces it.
- Tracker writes are baton's: fermata asks for them through `frontend.sh` (`Frontend` in `src/baton.rs`): `note` and `reply`
  (a `reopen` reply on `U` included), only when the user sends input, and `decide` and `resolve`, only for questions a session asks
  in its own pane (`prompts.rs`).
- Sessions come only from baton's state directory, read through the `baton-state` crate
  (`src/state.rs`). fermata registers no hooks of its own and opens no agent's files except a
  session's transcript pointer (and its workers' transcripts beside it). Agents are relaunched
  through baton's `frontend.sh resume-argv`, never by running `claude` or `kiro-cli`
  (`baton/scripts/test-agent-calls.sh` enforces it).
- Ticket systems live in per-context adapters (`<workspace>/fermata.yaml`), never in the core.
- The TUI is an ordinary client: `app.rs` and `ui.rs` reach data and actions only through `Api`
  (`api.rs`), and `server.rs` holds no logic of its own.
- The server listens on loopback only, and every request needs the token. No flag may widen that, and
  no path may come from a client.
- `/v1` only gains fields and values. Update `API.md` and re-bless `api-v1.json` with any change.
- Tests must never touch live tmux sessions, the real tracker or the real state directory: use
  the fakes in `routing.rs` and `core.rs`, and a scratch state root.
- Lives in the public maestro repo: no employer names, ticket keys, real URLs or personal paths
  in code, tests or docs.

## Build and test

fermata is a member of the root Cargo workspace (with baton-hook and baton-state): run these from
the repo root. The lockfile and `target/` are the root's.

```bash
cargo build --release -p fermata   # binary: target/release/fermata
cargo test -p fermata          # unit tests (no live side effects)
FERMATA_BLESS=1 cargo test -p fermata the_shape   # rewrite api-v1.json after adding to the API
cargo test -p fermata -- --ignored        # scratch-tmux integration test (creates and kills its own session)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
target/release/fermata --dump  # headless JSON of the joined task list
bash baton/scripts/test-fermata-frontend.sh   # no tracker, forge or baton script but frontend.sh
```

Inline comments: two lines max. Follow `.editorconfig`.
