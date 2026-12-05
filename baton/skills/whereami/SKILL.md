---
description: Report which baton context is active for the current directory, and the paths it resolves to (tracker, code root, worktree base). A quick debugging aid for context auto-detection.
allowed-tools: Bash(*)
---

## baton:whereami

Resolve and display the active context for the current working directory.

### Step 1 — Run the resolver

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
jq '{
  context: .name,
  resolved_by: ._match,
  workspace: ._workspace,
  tracker: .task_tracking.dir,
  code_root: .code_root,
  worktree_base: .worktree_base,
  member_repos: .member_repos,
  default_work_mode: .work_mode.default
}' <<<"$CTX"
```

### Step 2 — Explain

Print a one-line summary in plain language, e.g.:

> Active context: **personal** (resolved by *cwd* — you're inside a member repo). Tasks
> live in `<tracker>`; new work goes to worktrees under `<worktree_base>`.

A `cwd` match has two sources — the context's own workspace repo (checked first) or one of its
`member_repos` — and `._match` does not say which. Don't try to infer it by comparing the cwd to
`._workspace`: that's the registered workspace dir, and a context whose `home:` points elsewhere
matches on the `home` path instead, so the comparison says "member repo" for a context whose
`member_repos` is empty. If it matters, check the cwd against `._workspace`, the context's `home`
and its `member_repos` and report what you actually find; otherwise just say it resolved by cwd.
A context resolving from its own workspace dir is the normal home-session case, not a fallback.

If resolution failed (no context), relay the resolver's error and suggest `baton:configure`
(to create a context) or `cd` into a member repo.

If the cwd is a **worktree** rather than a member repo's primary clone, add one line pointing at
`baton:status`: this skill answers "which context am I in", and the follow-up question — "so what
is this worktree's task, and where does it stand?" — is that skill's, also read-only.

### Step 3 — Surface pending worktree cleanup

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"
"$TRK" list --label ready-for-worktree-delete 2>/dev/null | jq length
```

`tracker.sh` is the one seam to the task tracker; it resolves the context itself, so nothing here
needs `BEADS_DIR` or knows which backend answered. See `../../references/tracker.md`.

This still counts the **task-level** label, which is what `baton:finish` writes alongside the
branch registry entry — the right granularity for a "how much is waiting" number, even though
cleanup itself now prefers the per-branch signal.

If this is non-zero, say so explicitly — e.g. "3 worktrees are flagged ready for cleanup; run
`baton:cleanup-worktrees` to review them" — rather than leaving it to be discovered only when a `cleanup`
startup task happens to run.
