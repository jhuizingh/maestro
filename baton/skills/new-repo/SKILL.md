---
description: Create a new repository for the active context — proposes a name using the context's new_repo_prefix, requires your signoff, creates it on the context's forge under its owner (github.owner), and registers it as a member repo so context auto-detection picks it up.
argument-hint: "<short-name>"
allowed-tools: Bash(*), Read, Edit
---

## baton:new-repo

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
OWNER="$(jq -r '.github.owner' <<<"$CTX")"
PREFIX="$(jq -r '.github.new_repo_prefix // ""' <<<"$CTX")"
CODE_ROOT="$(jq -r '.code_root // "~/code"' <<<"$CTX" | sed "s|^~|$HOME|")"
WS="$(jq -r '._workspace' <<<"$CTX")"
FORGE="$BATON/scripts/forge.sh"   # the forge seam (references/forge.md): never call gh directly
```

### Step 2 — Propose the name + get signoff

Proposed repo name: `<PREFIX><short-name>` (from the skill's arguments). Show it and ask for explicit
confirmation (the context sets `github.signoff_required: true` by default — **always** confirm the
final name before creating anything). Let the user amend it.

### Step 3 — Create

After signoff:
```bash
NAME="<confirmed name>"
REPO="$("$FORGE" repo-resolve --owner "$OWNER" --name "$NAME" | jq -r .repo)"   # adds github.host
"$FORGE" repo-create "$REPO" --private --clone "$CODE_ROOT/$NAME"   # ask: --private or --public
cd "$CODE_ROOT/$NAME" && git commit --allow-empty -m "Initial commit" && git push -u origin HEAD
```
Ask public vs private (default private). If the user prefers a different visibility or an initial
README/license, honor that.

### Step 4 — Register as a member repo

Add the new repo to the context's `member_repos` in its `context.yaml` (so cwd auto-detection
finds it), unless a glob already covers it:

```bash
yq -i '.member_repos += ["'"$CODE_ROOT/$NAME"'"] | .member_repos |= unique' "$WS/context.yaml"
```

Report the repo URL and local path, and offer `baton:task-add` / `baton:start` to begin work in it.
