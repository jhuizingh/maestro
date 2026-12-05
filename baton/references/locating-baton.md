# Locating baton — the entry hop

Every baton script finds its siblings with `$(dirname "$0")`, so once a skill has reached *one*
script, nothing else needs locating. The hard part is that first hop: a skill's Bash block is a
fresh shell with no idea where the plugin lives. This is the one way every skill makes that hop.

## The cascade

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"    # …and every other script path, from $BATON
```

Copy it **verbatim**: the first seven lines must be identical everywhere they appear, and
`scripts/test-entry-hop.sh` fails on any copy that drifts. Every Bash block that needs a baton
script carries its own copy, because shell state does not survive from one block to the next.

The rungs, in order:

1. **`$CLAUDE_PLUGIN_ROOT`.** The harness sets it for a skill, but it does not reliably reach the
   Bash tool's shell, so it can't be the only rung. When it names a real root, nothing below runs,
   the dev clone check included.
2. **The locate pointer**, `${XDG_CONFIG_HOME:-$HOME/.config}/baton/root`: one line, the absolute
   path of an installed baton. An agent installer writes it when its agent leaves no install
   record of its own ([agent.md](./agent.md), `install`); Claude Code's does not, so on a
   Claude-only machine the file is absent and this rung changes nothing. It sits above the two
   Claude rungs below so that a machine moved to another agent is not held on a stale Claude
   plugin cache that was never removed.
3. **The install record.** `installed_plugins.json` names the `installPath` of the copy that
   `claude plugins update` last installed. Its `user` scope is preferred, the same choice
   `scripts/freshness/claude-code.sh` makes.
4. **The newest cached version.** This is a fallback for when there is no install record (or no
   `jq`). It is a last resort for a reason: the cache keeps every version ever downloaded side by
   side, so "newest directory" is not necessarily "installed". `scripts/freshness/claude-code.sh` documents a
   false pass that this exact shortcut produced. `sort -V` at least orders `0.10.x` above `0.9.x`,
   which a plain glob does not.
5. **The dev clone** (`~/code/maestro/baton`), **unless it is older.** When a clone exists it
   replaces whatever rungs 2–4 found, so contributors' setups keep working, but only if its
   `.claude-plugin/plugin.json` version is at least the installed copy's (version order, by
   `sort -V`). A clone that has fallen behind `main` would otherwise run an older baton than the
   one installed: on 2026-12-04 a clone at 0.42.x lacked `scripts/fermata-check.sh` while the
   installed plugin was 0.43.0, so doctor's fermata check silently did not run. Equal versions go
   to the clone, so work in progress on it is what runs. With nothing installed, the clone wins
   whatever its version; a clone with no readable version loses to an installed copy that has one.
   The check reads two local files and makes no network call: being behind `origin/main` *at the
   same version* is not caught, which is why every change that lands bumps the version.
6. **Fail loudly.** A non-zero exit with a message that names the fix. Never carry on with a path
   that doesn't exist: every later failure would then blame the wrong thing.

The cache root is always `${CLAUDE_CONFIG_DIR:-$HOME/.claude}`, never a hardcoded `~/.claude`.

## Where this does *not* apply

- **`scripts/*.sh`** resolve their siblings from `$(dirname "$0")`. They are already inside the
  plugin, so they need no cascade.
- **`hooks/*.sh`** are inside the plugin too, so they take the root from their own location
  (`$(cd -P "$(dirname "$0")/.." && pwd)`). That is exact: it is the running copy. They also
  fail *open* (`exit 0`) rather than loudly, since a hook that errors disrupts unrelated work.
- **`shell/baton.zsh`** runs outside any session. It has its own version-aware cache lookup
  (`_baton_newest_cached`), with the locate pointer above it.
- **fermata** (`fermata/src/baton.rs`, `locate_baton`) follows the same order as the cascade, in
  Rust.
