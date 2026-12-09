---
description: Get oriented on how baton works — a plain-language briefing covering contexts, the task model and its pluggable tracker, the worktree handoff, and the full baton skill catalog. Reports your registered contexts and which one is active. Run this on your first session.
allowed-tools: Bash(*), Read
---

## baton:onboard

Produce a short, plain-language briefing. Keep it scannable.

### Step 1 — Gather state

```bash
REG="${BATON_REGISTRY:-$HOME/.config/baton/registry.yaml}"
echo "Registry: $REG"
[ -f "$REG" ] && yq -r '.workspaces[]?' "$REG" || echo "(no contexts registered yet)"

# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"
"$RESOLVER" 2>/dev/null | jq -r '"Active here: \(.name) (via \(._match))"' || echo "Active here: (none — cd into a member repo, or configure a context)"
```

For each registered workspace, read its `context.yaml` `name` and `description`.

### Step 2 — Brief the user

Explain, in a few short sections:

1. **Contexts** — baton serves multiple project sets from one plugin. A context is a small
   workspace repo (`context.yaml` + `guidance.md`). The active context is auto-detected from
   your current directory — the workspace repo itself first, then its `member_repos` — falling
   back to the one marked `default`.
2. **Task model** — work is tracked in a task tracker chosen per context by
   `task_tracking.type` (beads is the built-in one). Every skill reaches it through one seam,
   `scripts/tracker.sh`, so the backend is swappable. Parents are planning containers; each
   worktree maps to exactly one **leaf task**, recorded twice from the two ends: an identity
   carrier written into the worktree at creation (`.git/worktrees/<name>/baton-identity`) answers
   "what task is this worktree?", and a branch-registry entry on the task answers "which branches
   belong to this task?". Neither is inferred from a name.
3. **The flow** — `baton:start` picks/creates a leaf and opens a worker session in a worktree;
   the worker runs `baton:resume` and works; `baton:finish` closes it; `baton:cleanup-worktrees`
   reviews finished worktrees and removes them with your confirmation.
   **Reviewing someone else's PR** is the same flow with one switch: `baton:start --review <PR>`
   opens a `pr-review` leaf and a worktree on the PR's head (`review/<n>-<head>`), `baton:resume`
   keeps it in step with the author's pushes, `baton:pr` refuses, and `baton:finish` closes the
   review whenever the reviewer says so, whatever the PR's state.
4. **Per-context session start** — `<name>-start` (e.g. `personal-start`) opens a home session
   that runs the context's startup tasks (align, tool check, cleanup review, status). It uses the
   current shell by default; set `work_mode.home: tmux-session` and each context instead gets its
   own tmux session that later `<name>-start`s reattach to rather than re-running startup.
5. **Customization** — startup tasks, lifecycle hooks, and preferences (`guidance.md`) all live
   in *your* workspace repo, edited via `baton:configure` or the retrospective — never the plugin.
   There are seven lifecycle hooks (`home.on_dispatch`/`on_cleanup`,
   `worker.on_resume`/`pre_pr`/`pre_finish`/`post_finish`, and `worker.on_review_notes` for
   review tasks); if the user wants the detail, point
   them at `references/hooks.md` rather than explaining each one here.

### Step 3 — List the skills

Print the catalog (one line each): `setup, doctor, configure, onboard, whereami, start,
resume, status, pr, finish, cleanup-worktrees, session-start, requests, split, new-repo, task-add,
task-list, remember`.

Worth one extra sentence in the briefing: `baton:status` is the read-only one. Everything else
in the worker half of that list does something — `resume` starts implementing, `pr` opens a PR,
`finish` closes the bead — while `status` only reports where the current worktree's task stands,
so it is the safe thing to run when you've forgotten what a session was doing.

### Step 4 — Suggest a next step

- No contexts registered → suggest `baton:configure` to create the first one.
- Contexts exist → suggest `<name>-start` or `baton:start`.
