---
description: List tasks in the active context's tracker — ready work, in-progress, or a full tree — with optional filtering. Thin wrapper over the tracker seam, context-resolved so it reads the right backend and database.
argument-hint: "[ready | in-progress | all | --status <s> | --label <l>]"
allowed-tools: Bash(*)
---

## baton:task-list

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
jq -r '"Context: \(.name)  tracker: \(.task_tracking.dir)  type: \(.task_tracking.type // "beads")"' <<<"$CTX"
```

`tracker.sh` is the one seam to the task tracker — `task_tracking.type` picks the backend behind
it, so this skill works the same whether that is beads, Jira or anything else. Never call `bd`
here. The verb set is documented in `../../references/tracker.md`.

### Step 2 — List

Map the skill's arguments to a verb:
- `ready` (default) → `"$TRK" ready`
- `in-progress` → `"$TRK" list --status in_progress`
- `all` → `"$TRK" list --status all`
- a parent id → `"$TRK" children <id>` (subtasks)
- anything else → the flags `list` accepts: `--status <s>`, `--label <l>`, `--limit <n>`

Every one of those returns a JSON **array of task objects** (`id`, `title`, `status`, `labels`,
`parent`, …) — the same shape from every backend, so format it with `jq` rather than reading a
backend's own rendering.

### Step 3 — Rank, then present

Pipe the array through `pr-review.sh rank` before presenting it, and keep the order it returns:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"
"$TRK" ready | "$BATON/scripts/pr-review.sh" rank      # or whichever verb Step 2 picked
```

`rank` puts every review of somebody else's PR that is still waiting on you **first**, then any
review whose state it could not read, and keeps the tracker's order for everything else. It adds
`review_pending` (`yes`/`unknown`/`no`) to each task and a `review_why` to each `pr-review` one.
Show a waiting review with its reason (e.g. "review requested") so the top of the list explains
itself, and an `unknown` one as "review status unknown" with its reason, never as not waiting. Do not re-sort by priority or anything else
afterwards — the rule lives in `rank` only (`../../references/tracker.md`, "Ranking: review
tasks waiting on you").

Present it compactly: id, title, status, and parent/child relationship where relevant. Point out
which items are ready to `baton:start`.
