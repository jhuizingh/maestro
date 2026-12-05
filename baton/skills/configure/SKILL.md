---
description: Create or edit a baton context — a small workspace repo holding a context.yaml (task tracker, member repos, GitHub owner, work mode, startup tasks, hooks) plus a guidance.md. Registers it so its <name>-start command appears. Re-run anytime to adjust tasks, tools, hooks, or the retrospective.
argument-hint: "[context-name] | register <path> | edit <name>"
allowed-tools: Bash(*), Read, Write, Edit
---

## baton:configure

Guided setup/editing of a context. All per-context behavior lives in the workspace repo this
creates — never in the plugin.

### Step 0 — Pick a mode

- No arguments, or a bare name → **create a new context** (default flow below).
- `register <path>` → the workspace repo already exists; validate it has a `context.yaml`, then
  just add its path to the registry (Step 8) and stop.
- `edit <name>` → load that context's `context.yaml`, ask which field(s) to change, rewrite the
  file, then **validate it** (Step 9's `validate-context.sh` call) and stop. Re-read it first so
  edits are against current state.

### Step 1 — Core identity

Ask (offer sensible defaults):
- **name** (slug, e.g. `personal`, `client`) — also the `<name>-start` command and, by
  convention, the workspace repo `~/code/<name>-workspace`.
- **description** — one line.
- **default?** — should this be the fallback when cwd matches no workspace or member repo?
  (Only one context should be `default: true`; if another already is, warn.)

### Step 2 — Task tracking

- **type** — which tracker backend this context uses. Default `beads`, and the only one
  implemented; `scripts/tracker/<type>.sh` is what a value here selects, and the schema's enum
  lists what actually exists. See `../../references/tracker.md` before offering anything else.
- **bd_version / bd_bin** (beads only) — the exact bd version every writer of this tracker runs,
  and the binary to run it with (default `bd`). Ask which version the tracker's other writers
  (machines, images) use — for a brand-new tracker, the bd installed here (`bd version`) — and
  pin it. Suggest a separate `bd_bin` such as `bd-<name>` only when another context on this
  machine pins a different version. Why it matters, and how to bump it later:
  `../../references/tracker.md` (beads: which `bd`, and which version).
- **dir** — the tracker directory. Convention: a dedicated repo `~/code/<name>-task-tracking`,
  with the backend's own directory inside it (`.beads` for beads).
  Offer to **create it now**, through the seam rather than by calling a backend tool:
  ```bash
  # Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
  BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
  _BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
  [ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
  [ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
  [ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
  [ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
  TRK="$BATON/scripts/tracker.sh"
  TT="$HOME/code/<name>-task-tracking"
  mkdir -p "$TT" && ( cd "$TT" && git init -q )
  "$TRK" --type <type> init "$TT/.beads"        # brand-new tracker, nothing exists anywhere
  ```
  `--type` is needed here and essentially nowhere else: there is no context yet for the seam to
  read the backend from.

  **`init` is correct only here** — a brand-new tracker with no history anywhere yet. If the user
  instead points at an **existing** tracker (this machine or another), never re-run `init` against
  it and never copy its backend config file wholesale — validate the dir exists, and if it needs
  setting up fresh in this location use `"$TRK" --type <type> bootstrap <dir>` instead
  (non-destructive, auto-detects the right action). For beads specifically, `init` against a
  project whose tracker already exists elsewhere creates a second Dolt history with no common
  ancestor, which looks like it worked until the two need to merge; see `baton:beads` for the
  full init-vs-bootstrap rule and why it matters.
- **sync** — does this tracker have a remote? Default yes: baton pulls it at session start,
  pushes it after every tracker write, and reports drift. Write `sync: false` under
  `task_tracking` **only** for a tracker that deliberately lives on one machine — with the key
  absent and no remote configured, every sync step warns instead of skipping. For a new tracker
  that should have a remote, add it now (for beads, `baton:beads` covers `bd dolt remote add`);
  Step 9 pushes to it once the context exists.

### Step 3 — GitHub

- **host** — default `github.com`.
- **owner** — the account/org new repos are created under and PRs target. Ask explicitly.
- **new_repo_prefix** — prefix for new repos this context creates (e.g. `myproj-`); may be empty.
- **signoff_required** — default `true` (baton:new-repo asks before creating).

### Step 4 — Paths

- **home** — the workspace repo `<name>-start` opens the orchestrator in. Default
  `~/code/<name>-workspace`.
- **code_root** — default `~/code`.
- **worktree_base** — default `"{code_root}/{repo}-worktrees"`.

### Step 5 — Member repos

Ask which repos belong to this context — the main cwd-based auto-detection key. (The workspace
repo itself needs no entry; it always resolves to its own context.) Accept explicit
paths and globs (e.g. `~/code/myproj-*`). Offer to scan `code_root` and let the user tick which
subdirectories belong here. Store under `member_repos`.

### Step 6 — Work mode, tools, startup tasks

- **agent.type** — the coding agent this context's home and worker sessions run in:
  `claude-code` (default; omit the `agent` block) or `kiro` (kiro-cli). The schema's enum lists the
  backends that exist; see `../../references/agent.md`. For `kiro`, also ask:
  - **agent.kiro.agent** / **agent.kiro.model** — optional `--agent` / `--model` for launched
    sessions. Default empty (kiro's own defaults). A custom kiro agent sees baton's skills only if
    its `resources` include them, so suggest leaving `agent` empty unless they have one set up.
  - Then say that kiro needs baton installed into it, from a git clone of maestro (not a
    worktree): `<clone>/baton/scripts/agent.sh --type kiro install`. It installs the `baton`
    power (the skills, named `baton-<x>`), `~/.kiro/hooks/baton.json` and the locate pointer.
    Offer to run it; `baton:doctor` checks the result.
- **work_mode.default** — `worktree-new-session` (default) | `worktree-same-session` | `in-place`.
  This is about how a **task** starts.
- **work_mode.home** — `inline` (default) | `tmux-session`: where `<name>-start` opens the
  **orchestrator**. `inline` runs the agent in the shell they typed it in; `tmux-session`
  gets-or-creates one tmux session per context, and a later `<name>-start` reattaches to it
  instead of starting a second orchestrator. Worth offering once the user has (or plans) more
  than one context — inline mode stacks every context's orchestrator into whichever session they
  happen to be in. Only offer `tmux-session` if `tmux` is on PATH.
- **naming.home_session** — only worth asking if they chose `tmux-session` and dislike the
  default. Default `"{context}-home"`; `{context}` is the only placeholder.
- **handoff.launcher** — only asked when `work_mode.default` is `worktree-new-session`. Default
  `""`, meaning **plain tmux**: baton creates a detached session itself and switches to it, which
  works out of the box with no wrapper. Offer the alternative only if they want it: any command
  that takes a worktree path (e.g. a `tmuxinator` wrapper).
- **handoff.args** — optional, only worth asking if they named a launcher that needs more than a
  path. Default `["{worktree}"]`. Available placeholders: `{worktree}`, `{branch}`, `{leaf}`,
  `{slug}`, `{session_name}`, `{session_title}`, `{agent_args}` (the agent's flags; `{claude_args}`
  is the same value under its older name). Mention that a launcher can
  equally read `$SESSION_NAME` / `$SESSION_TITLE` from its environment — baton exports the whole
  identity group — so a launcher never has to derive its own session name or title.
- **handoff.dangerous** — launch worker sessions unattended (Claude Code:
  `--dangerously-skip-permissions`; kiro: `--trust-all-tools`, which kiro confirms on every launch
  until `chat.disableTrustAllConfirmation` is set — `baton:doctor` checks it). Default
  `true`, since a worker session is expected to run unattended in an isolated worktree; say that
  plainly and let them decline.
- **required_tools** — extra tools beyond baton's baseline (e.g. `node`, `docker`); may be empty.
- **startup_tasks** — what `baton:session-start` runs every time. Default (preselected):
  `align, doctor, cleanup, status`. Let the user reorder, drop, or add custom entries (a shell
  command string or a natural-language step). Mention the opt-in `sweep` (`sweep 10m|15m|20m|30m|60m`,
  default 30m), which re-checks for stuck work while the home session lives; don't preselect it.
- **naming** — don't ask; the plugin's defaults are good and the block is optional. Write it only
  if the user brings it up or wants something specific. It overrides how a task's names are built
  (see `scripts/task-identity.sh`):
  ```yaml
  naming:
    slug: written                     # or `slugify` to opt back into mechanical truncation
    branch: "{leaf}-{slug}"           # git branch; used RAW, so '/' and uppercase are allowed
    branch_fallback: "{leaf}-{slug}"  # optional: branch for a ticketless task when `branch` uses {jira}
    dir: "{leaf}-{slug}"              # worktree directory; sanitized to one path segment
    session_name: "{slug}-{leaf}"     # tmux session; sanitized to [A-Za-z0-9_-]
    session_title: "{slug_prose} ({leaf})"
  ```
  **`naming.branch` is the one to reach for when an organisation dictates branch names.** Set it
  to `"{jira}/{slug}"` and baton mints `DOT-1234/some-description` while the worktree directory
  keeps the bead id (`{leaf}-{slug}`) so the path stays greppable. Identity does not ride on
  either name: `baton:start` writes an identity carrier into the worktree and every other skill
  reads that, so the branch is free to be whatever the org wants. If you use `{jira}`, note that
  `baton:start` must be able to supply the key (`--jira`) — decide where the context records it
  on a bead (a label, a field) and say so in `guidance.md`. If some tasks have no ticket (local
  work), ask whether to set **`naming.branch_fallback`** (e.g. `"{leaf}-{slug}"`): with it, a
  task with no key gets that branch; without it, `baton:start` refuses to mint one. The
  fallback may not use `{jira}` itself.

### Step 7 — Hooks, retro, guidance

- **hooks** — scaffold empty lists the user can fill later. Two groups by session context:
  `home` (`on_dispatch`, `on_cleanup`) and `worker` (`on_resume`, `pre_pr`, `pre_finish`,
  `post_finish`, `on_review_notes`). `pre_pr` runs from `baton:pr`, right before a PR is opened — the extension point
  for whatever should gate a PR in this context (typecheck, lint, a changelog script, a
  project-specific check). `on_review_notes` is for contexts that review other people's PRs
  (`baton:start --review`) and keep tickets: it receives an approved review's non-blocking notes
  so they land on the ticket linked to the PR. Ask how a PR names its ticket (a key in the title,
  a link in the body) and seed it only if they want it; empty means the notes stay in the review.
  Ask if they want to seed any now (e.g. `worker.pre_finish: ["npm test"]`). If the user wants
  detail on when a hook fires or which variables it gets, point them at
  `../../references/hooks.md` (resolve relative to
  the baton root `$BATON` — `../../references/locating-baton.md` shows how it is found)
  rather than re-explaining it here.
  Seed `home.on_cleanup` by default (rather than empty) with a tmux teardown, since the
  new-session handoff leaves a stale session behind otherwise — `baton:cleanup-worktrees` runs
  these actions per removal with the identity group (`$LEAF`, `$SLUG`, `$BR`, `$DIR`,
  `$SESSION_NAME`, `$SESSION_TITLE`) and `$WT` (worktree path) set in the environment:
  ```yaml
  on_cleanup:
    - '[ -n "$SESSION_NAME" ] && [ "$SESSION_NAME" != "$([ -n "$TMUX_PANE" ] && tmux display-message -p -t "$TMUX_PANE" "#S" 2>/dev/null)" ] && tmux kill-session -t "=$SESSION_NAME" 2>/dev/null || true'
  ```
  `$SESSION_NAME` is the exact string `baton:start` used to create the session — both come from
  `scripts/task-identity.sh`, so this needs no adjustment for a custom `handoff.launcher`
  (a launcher is *handed* `$SESSION_NAME` rather than deriving one). Seed the line exactly as
  written, guards included — a bare `tmux kill-session -t "$SESSION_NAME"` kills the home session
  itself when the name is empty or names it; `references/hooks.md` (`home.on_cleanup`) says why
  each guard is there.
  If any member repo picked in Step 5 has an `.envrc` (check with `[ -f <repo>/.envrc ]`) or the
  user says they use direnv, offer to seed `home.on_dispatch` with the copy-then-allow pattern —
  `git worktree add` never checks out gitignored files (`.envrc` is always gitignored) and
  `post-checkout` doesn't reliably fire for worktrees to compensate (confirmed on git 2.51.0), so
  the copy must be an explicit dispatch step; and direnv treats a copy as new/unapproved content
  at its new path even when identical to an already-allowed `.envrc` elsewhere, so the `allow`
  must immediately follow it or the new worker session opens blocked (confirmed 2026-07-27):
  ```yaml
  on_dispatch:
    - "Copy .envrc from the repo root into the new worktree if the repo has one and the worktree doesn't yet: cp \"$REPO/.envrc\" \"$WT_BASE/$BR/.envrc\" only when [ -f \"$REPO/.envrc\" ] && [ ! -f \"$WT_BASE/$BR/.envrc\" ]."
    - "Immediately after the .envrc copy above, pre-approve it so direnv doesn't block the new session: (cd \"$WT_BASE/$BR\" && direnv allow) only when [ -f \"$WT_BASE/$BR/.envrc\" ] && command -v direnv >/dev/null 2>&1."
  ```
- **retro** — enable the "what could have gone better?" prompt? Default `enabled: true`,
  `when: [finish]`.
- **guidance** — filename for the evolving preferences doc, default `guidance.md`.

### Step 8 — Write the workspace repo

Create `~/code/<name>-workspace` (git init if new) and write these files.

`context.yaml` (fill from the answers; this is the exact schema skills read):

```yaml
name: <name>
default: <true|false>
description: <description>

task_tracking:
  type: beads                       # selects scripts/tracker/<type>.sh; beads is the only one built
  dir: ~/code/<name>-task-tracking/.beads
  bd_version: <x.y.z>               # beads: every writer of this tracker runs exactly this bd
  # bd_bin: bd-<name>               # only if this machine needs a second bd for this tracker

github:
  host: github.com
  owner: <owner>
  new_repo_prefix: <prefix>
  signoff_required: true

home: ~/code/<name>-workspace
code_root: ~/code
worktree_base: "{code_root}/{repo}-worktrees"

member_repos:
  - <path-or-glob>

work_mode:
  default: worktree-new-session
  home: inline          # or tmux-session: one dedicated tmux session per context

required_tools: []

startup_tasks:
  - align
  - doctor
  - cleanup
  - status

handoff:
  launcher: ""          # empty = plain tmux (no wrapper needed); or a command taking a path
  args: ["{worktree}"]  # only if the launcher needs more than a path
  dangerous: true

guidance: guidance.md

hooks:
  home:
    on_dispatch: []
    on_cleanup:
      - '[ -n "$SESSION_NAME" ] && [ "$SESSION_NAME" != "$([ -n "$TMUX_PANE" ] && tmux display-message -p -t "$TMUX_PANE" "#S" 2>/dev/null)" ] && tmux kill-session -t "=$SESSION_NAME" 2>/dev/null || true'
  worker:
    on_resume: []
    pre_pr: []
    pre_finish: []
    post_finish: []
    on_review_notes: []

retro:
  enabled: true
  when: [finish]
```

`guidance.md` — seed with a header:

```markdown
# Guidance — <name>

Evolving preferences and conventions for this context. baton skills read and honor this on
every run. `baton:remember` and the retrospective append here.
```

`CLAUDE.md` — a short note that this is a baton workspace repo and that `baton:session-start`
runs the context's startup tasks. For `agent.type: kiro`, write it as `AGENTS.md` instead (kiro
reads `AGENTS.md`, not `CLAUDE.md`) and name the skill `baton-session-start`.

`.claude/settings.json` (Claude Code only) — pre-approve the session-start script if you add one:
```json
{ "permissions": { "allow": [] } }
```

### Step 9 — Register + validate

Add the workspace path to the registry (idempotent):

```bash
REG="$HOME/.config/baton/registry.yaml"
WS="$HOME/code/<name>-workspace"
yq -i '.workspaces += ["'"$WS"'"] | .workspaces |= unique' "$REG"
yq '.workspaces' "$REG"
```

Then validate the file you just wrote against the config schema — this is the cheapest possible
moment to catch a typo, since a misspelled key would otherwise silently fall back to a default
with no error:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
VALIDATE="$BATON/scripts/validate-context.sh"
"$VALIDATE" "$HOME/code/<name>-workspace/context.yaml"
```

Fix anything it reports before moving on. Then check resolution from three places — the new
workspace repo itself, a member repo, and somewhere outside both — since each exercises a
different rung (the workspace dir, `member_repos`, and the `default: true` fallback):

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"
"$RESOLVER" | jq '{name,_match}'
```

Unless `task_tracking.sync` is `false`, push the tracker and confirm it matches its remote — the
first push from a new tracker is the one most likely to be forgotten, and until it happens every
other machine bootstraps an empty tracker:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TS="$BATON/scripts/tracker-sync.sh"
( cd "$HOME/code/<name>-workspace" && "$TS" push && "$TS" check )
```

A warning here (no remote configured) is the moment to fix it, not something to note and move
past.

Tell the user to open a new shell (or `source ~/.zshrc`) for the `<name>-start` command to
appear. Suggest `<name>-start` or `baton:start` as the next step.
