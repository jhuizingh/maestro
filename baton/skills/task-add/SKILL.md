---
description: Quick-capture a task into the active context's tracker. Optionally make it a child of a parent (to pre-decompose a ticket into per-worktree subtasks), add labels, or mark it autonomous-safe. Thin wrapper over the tracker seam, context-resolved so it hits the right backend and database.
argument-hint: "<task text> [--parent <id>] [--label <l>] [--autonomous-safe]"
allowed-tools: Bash(*)
---

## baton:task-add

### Step 1 — Resolve context

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"
CTX="$("$RESOLVER")" || { echo "$CTX"; exit 1; }
TRK="$BATON/scripts/tracker.sh"
jq -r '"Adding to context: \(.name)"' <<<"$CTX"
```

`tracker.sh` is the one seam to the task tracker — `task_tracking.type` picks the backend behind
it. Never call `bd` here; the verb set is documented in `../../references/tracker.md`.

### Step 2 — Create the task

`create` prints **only the new id**, so it is safe to capture directly.

```bash
NEW="$("$TRK" create "<task text>")"                                  # simple capture
NEW="$("$TRK" create "<task text>" --parent <id>)"                    # a child leaf under a parent
NEW="$("$TRK" create "<task text>" --labels "a,b" --description "…")" # with labels / body
```

- A `repo-<name>` label routes the task to that member repo when `baton:start` runs.
- `--autonomous-safe` is shorthand for `--labels autonomous-safe` (merged with any other
  `--label`s given). Only offer/use it when the user says the task is low-impact and easy
  enough that a worker session can go all the way through implementation, PR, merge, and
  `baton:finish` cleanup without waiting on human review at any of those gates — don't infer
  it from task text alone. `baton:start` surfaces the label when dispatching, and
  `baton:resume`/`baton:pr`/`baton:finish` honor it; see those skills for what it actually
  changes. When you do set it, also leave the provenance note, quoting the user's words:
  `"$TRK" note "$NEW" "autonomous-safe granted $(date +%F) by the user at creation: \"…\""`.
  This and the rule on who may grant it later are in the README's
  [Autonomous-safe tasks](../../README.md#autonomous-safe-tasks).

Echo the resulting id and title (and, if applicable, that it's marked autonomous-safe). If the
user gave multiple tasks, create each. Confirm and, if they want, offer `baton:start <id>` to
begin one now.

### Step 3 — Push the tracker

Once, after the last `create`:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TS="$BATON/scripts/tracker-sync.sh"
[ -x "$TS" ] && "$TS" push
```

It never fails this skill: a skipped push (`task_tracking.sync: false`) is silent, and a missing
remote or failed push is one line — relay that line to the user as-is. See "Keeping a tracker in
step with its remote" in `../../references/tracker.md`.
