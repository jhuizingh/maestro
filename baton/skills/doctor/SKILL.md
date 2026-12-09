---
description: Verify this machine has every tool baton needs and that the active context is sound — the baseline (git, yq, jq); the forge backend's tools (GitHub: gh); the task tracker backend's tools and health (for beads, bd_bin at exactly the pinned bd_version); tmux and any handoff.launcher for the worktree-new-session mode; the context's required_tools; the baton-hook binary that runs baton's hooks (and, when installed, that fermata is new enough); the coding agent's own health through the agent seam (for kiro, kiro-cli, its login, the power, the hooks file, the locate pointer and trust-all acceptance); context.yaml against baton's schema; and an unguarded tmux teardown in hooks.home.on_cleanup. Offers to install or fix anything missing. Runs at setup and on every session start.
allowed-tools: Bash(*)
---

## baton:doctor

Check the environment and report what's missing, then offer to fix it. Non-destructive:
never installs anything without asking.

### Step 1 — Resolve context (best-effort)

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
RESOLVER="$BATON/scripts/resolve-context.sh"
CTX="$("$RESOLVER" 2>/dev/null || true)"
```

If `CTX` is empty (no context yet — e.g. during first-run setup), continue with just the
baseline checks below.

### Step 2 — Determine the tool list

Baseline (always required): `git`, `yq`, `jq`.

**The forge's tools come from the forge** (`integration.forge`, default GitHub, whose backend
declares `gh`), the same way the tracker's do below:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
FCAPS="$("$BATON/scripts/forge.sh" capabilities 2>/dev/null)" || FCAPS=""
FORGE_TOOLS="$(printf '%s' "$FCAPS" | jq -r '.tools[]?' 2>/dev/null | tr '\n' ' ')"
FORGE_TYPE="$(printf '%s' "$FCAPS" | jq -r '.type // "?"' 2>/dev/null)"
```

If `capabilities` fails, report it plainly (an unknown `integration.forge`, or a backend script
that won't run) rather than silently checking nothing.

**The tracker's tools come from the tracker, not from this list.** `bd` used to be hardcoded
here; it is now whatever the context's `task_tracking.type` backend declares, so a context on a
different backend is checked for *its* tools instead of failing on a `bd` it never needed:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TRK="$BATON/scripts/tracker.sh"
CAPS="$("$TRK" capabilities 2>/dev/null)" || CAPS=""
TRACKER_TOOLS="$(printf '%s' "$CAPS" | jq -r '.tools[]?' 2>/dev/null | tr '\n' ' ')"
TRACKER_TYPE="$(printf '%s' "$CAPS" | jq -r '.type // "?"' 2>/dev/null)"
```

If `capabilities` itself fails, say so and name the type from the context — that means either an
unimplemented `task_tracking.type` or a backend script that won't run, and both are worth
reporting plainly rather than silently checking nothing.

Conditional — required only when the context's configuration actually asks for them:

- `tmux` — needed by the `worktree-new-session` work mode (the default plain-tmux handoff)
  **and, independently, by `work_mode.home: tmux-session`**. Either one alone is enough to
  require it, so check both — a context that opens its home session in tmux still needs tmux
  even if its tasks never leave the current session.
- The context's `handoff.launcher`, **if** it sets one (e.g. `tmuxinator`). Check the launcher
  command itself, not `tmuxinator` specifically — the default is plain tmux with no wrapper, so
  a missing `tmuxinator` is only a problem for contexts that actually ask for it. Only relevant
  to `worktree-new-session`.

```bash
COND=""
if [ -n "$CTX" ]; then
  WM="$(jq -r '.work_mode.default // "worktree-new-session"' <<<"$CTX")"
  HM="$(jq -r '.work_mode.home // "inline"' <<<"$CTX")"
  # Two independent reasons to need tmux; don't let the second one hide behind the first.
  { [ "$WM" = "worktree-new-session" ] || [ "$HM" = "tmux-session" ]; } && COND="tmux"
  if [ "$WM" = "worktree-new-session" ]; then
    L="$(jq -r '.handoff.launcher // ""' <<<"$CTX")"
    [ -n "$L" ] && COND="$COND ${L%% *}"
  fi
fi
```

Context extras: if `CTX` is non-empty, add `.required_tools[]`:

```bash
EXTRA=""
[ -n "$CTX" ] && EXTRA="$(jq -r '.required_tools[]?' <<<"$CTX" 2>/dev/null | tr '\n' ' ')"
echo "Extra tools for this context: ${EXTRA:-<none>}"
```

**Optional** — never required, never a ❌, and never blocks anything:

- `check-jsonschema` — upgrades Step 6's config validation from the built-in jq subset checker to
  a full JSON Schema validator. Report it as `⚪ optional` when absent, with the one-line reason,
  and only offer to install it (`brew install check-jsonschema`) if the user asks. Do **not**
  nag about it on every session start — doctor is a default startup task, and this is a
  nice-to-have for a file that changes rarely.

### Step 3 — Check presence

For each tool in `git yq jq $FORGE_TOOLS $TRACKER_TOOLS $COND $EXTRA`, run `command -v <tool>` and record
present/missing. Print a checklist, marking conditional tools with what needs them:

```
baton doctor — <context or "no context">
  ✅ git        ✅ yq        ✅ jq
  ✅ gh         (forge: github)
  ✅ bd         (task tracker: beads)
  ✅ tmux       (worktree-new-session handoff; tmux-session home)
  ❌ node       ✅ docker
  ⚪ check-jsonschema  (optional — fuller config validation)
```

With no context resolved, check the baseline plus the default backend's tools (`tracker.sh` falls
back to `beads` with no context), and note that handoff tools depend on the context's work mode.

### Step 3b — Check the tracker backend's health

A tool being *present* is not the same as it being the *right* one. For beads, a `bd` newer than
the tracker's other writers migrates the schema on first use and forks the tracker; an older one
can't read it. So ask the backend whether its tool is the right version and can read this
tracker — through the seam, so another backend reports its own checks:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
HEALTH="$("$BATON/scripts/tracker.sh" health 2>/dev/null)"; HRC=$?
[ "$HRC" -eq 4 ] && echo "(tracker backend has no health check)"
[ -n "$HEALTH" ] && jq -r '.checks[] | "\(.status)\t\(.name)\t\(.detail)"' <<<"$HEALTH"
```

Print each check under the tool checklist — `✅` ok, `⚠️` warn, `❌` fail, `⚪` skip — with its
detail verbatim:

```
  ✅ bd-iq      bd-iq → ~/.local/bin/bd-iq
  ❌ version    bd 1.1.2 is older than the pinned 1.3.1
  ✅ tracker    bd 1.1.2 reads ~/code/jbh-task-tracking/.beads
  ⚠️ homebrew   Homebrew beads is installed (beads 1.3.1) — …
```

Nothing to report (exit 4, or no context) — say nothing beyond the one line above. For what each
beads check means, and why, see `../../references/tracker.md` (beads: which `bd`, and which
version).

### Step 3c — Check the hook binary

baton's agent hooks are one Rust binary, `baton-hook`, run through the plugin's `hooks/run` shim
(`../../README.md`, *The hook binary*). Without it the shim fails **open**: the guards allow
everything. Ask whether it is installed and at the plugin's version:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
HOOKBIN="$("$BATON/scripts/hook-binary.sh" check 2>/dev/null)"
[ -n "$HOOKBIN" ] && jq -r '"\(.status)\tbaton-hook\t\(.detail)"' <<<"$HOOKBIN"
```

Print it with the other checks (`✅` ok, `⚠️` warn, `❌` fail). Every agent's hooks run the shim
(this plugin's `hooks.json`, and a kiro install's hooks file), so a missing binary is a failure:
the shim fails open, and baton's guards and session-start orientation are off until it is
installed.

Then fermata, which is optional. From 0.5.0 it reads schema 2 of baton's state directory (and
calls `frontend.sh` for the rest); an older binary reads a schema nothing writes any more, or the
retired fermata plugin's session records, and shows nothing:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
"$BATON/scripts/fermata-check.sh" | jq -r '.checks[] | "\(.status)\t\(.name)\t\(.detail)\t\(.fix // "")"'
```

No fermata on the machine prints nothing; say nothing about it either. Below 0.5.0 it is a
warning, never a failure: baton works without fermata. Its `fix` is a reinstall pinned like the
hook binary's: `--rev` the commit this plugin was installed from. When the check's `pin` says no
commit is recorded (a dev clone, a kiro install), the fix builds main HEAD: say so, as for the hook
binary below. It is also a warning when fermata is **behind the plugin**: older than the fermata
version at the commit this plugin was installed from (read from the marketplace clone at that
commit). A newer fermata is fine. With no commit recorded, or a clone that lacks it, only the
0.5.0 floor is checked. (The retired fermata *plugin*, still
installed or enabled, is reported by the agent's own `health` in Step 3d.)

Last, the two binaries together. The plugin updates itself on every session start, but neither
binary does, and a worker that merges a change to either never reinstalls it; without this they
drift release after release while each check above reads as a mere `warn`:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
DRIFT="$("$BATON/scripts/hook-binary.sh" drift 2>/dev/null)"
[ -n "$(jq -r '.command // empty' <<<"$DRIFT")" ] && jq -r '"⚠️ behind this plugin: \(.line)\n   rebuild: \(.command)"' <<<"$DRIFT"
```

Silent when nothing is behind (and about fermata entirely when it is not installed). Otherwise it
is **one** line naming each binary's installed → wanted version, and **one** command that rebuilds
every binary that is behind at the plugin's installed commit
(`cargo install --locked --force --git <repo> --rev <commit> baton-hook fermata`). Step 4 offers
that command in place of the separate baton-hook and fermata fixes.

### Step 3d — Check the agent

The coding agent this context runs in (`agent.type`, default `claude-code`) reports its own
checks through the agent seam (`../../references/agent.md`, `health`), the same shape as the
tracker's:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
AHEALTH="$("$BATON/scripts/agent.sh" health 2>/dev/null)"; ARC=$?
[ "$ARC" -eq 4 ] && echo "(agent backend has no health check)"
[ -n "$AHEALTH" ] && jq -r '.checks[] | "\(.status)\t\(.name)\t\(.detail)\t\(.fix // "")"' <<<"$AHEALTH"
```

Print them under the other checks, with the same marks. For `claude-code` that is one line, the
`claude` binary. For `kiro` it is the `kiro-cli` binary and its login, the `baton` power at this
baton's version, the hooks file (`~/.kiro/hooks/baton.json`) running this baton's `hooks/run`,
the locate pointer, and `trust-all` (whether kiro still confirms `--trust-all-tools` on every
launch, which stops an unattended worker at a prompt).

### Step 4 — Offer to fix

If everything is present and healthy, print "All required tools present." and stop.

Otherwise list what's missing and offer to install it. Prefer Homebrew on macOS
(`brew install <formula>`) where the tool has a known formula (`gh`, `tmux`, `tmuxinator`,
`yq`, `jq`, `node`). For anything without an obvious install path (or a context-specific tool),
tell the user the tool is missing and ask how they'd like to handle it — do **not** guess an
installer. Only run an install command after the user confirms.

**The tracker's own tool is never a Homebrew install.** `brew install beads` installs the latest
bd, which is exactly what a version pin exists to stop. The backend installs its tool itself,
checksum-verified, at the context's pinned version:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
"$BATON/scripts/tracker.sh" install-tool        # beads: the pinned release, as task_tracking.bd_bin
```

**The hook binary** (Step 3c `warn` or `fail`): offer to build and install it with cargo, which
puts it in `~/.cargo/bin` where the shim looks first. The check's `install` field is the exact
command: it builds the commit this plugin was installed from (`--rev`), so the binary matches the
plugin. When the check's `pin` says no commit is recorded (a dev clone, a kiro install), it builds
the repo's main HEAD instead, which can be a newer version than the plugin: say so. It needs a Rust
toolchain (1.91 or newer); if `cargo` is missing, say so and point at https://rustup.rs rather than
installing Rust unasked.

**Update the plugin first.** The binary is built for the plugin it is installed from, so on an old
plugin, installing it builds an old binary. Before offering the install, ask the agent whether
baton itself is current:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
"$BATON/scripts/agent.sh" freshness --no-fetch | jq -r '"\(.state)\t\(.action)\t\(.command)"'
```

On `update-available`, say to update first: run its `command` (for Claude Code, `claude plugins
update baton@maestro`), restart the session (`restart-needed` asks for the restart alone), and run
baton:doctor again there. A baton:doctor older than 0.37.0 knows nothing about `baton-hook`, so on
such a plugin this step never comes up: the README's install steps say to update first for that
reason. Any other state, offer the install. **When Step 3c's drift line named anything**, offer its one
combined `command` instead of `hook-binary.sh install` and fermata's `fix`, so both binaries are
rebuilt at the same commit in one go, and run it only on a yes. Never install, update or rebuild
either binary without one. Otherwise offer the install below.

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
"$BATON/scripts/hook-binary.sh" install     # cargo install --locked --force --git <this plugin's repo> --rev <its installed commit> baton-hook
```

**The agent** (Step 3d): each failing or warning check carries a `fix`. Offer it, and run it only
on a yes:

- `agent.sh install` / `agent.sh update` — run as `"$BATON/scripts/agent.sh" install` (or
  `update`). For kiro it must run from a primary git clone of maestro; if it refuses because
  `$BATON` is a worktree or a plugin cache, say so and give the clone's path to run it from.
- `kiro-cli login` — a human step (it opens a browser); tell the user to run it with `! kiro-cli
  login` rather than running it yourself.
- `kiro-cli settings chat.disableTrustAllConfirmation true` — accepts kiro's `--trust-all-tools`
  warning for this machine, so unattended workers launch without stopping. That is the user's
  risk decision, so explain it and ask; never set it as part of a batch of fixes.
- `claude plugins uninstall fermata@maestro` (the retired fermata plugin) — offer it; run on a yes.
- Anything else — show the `fix` and ask.

When to offer the tracker's tool depends on what `health` said:

- **`tool` failed (not installed)** — offer `install-tool`. Nothing else on this machine is
  running a bd for this tracker yet, so installing the pinned version moves nobody.
- **`version` failed (installed, wrong version)** — **report it; don't offer the install
  unprompted.** A tracker's bd version is shared by every writer — other machines, container
  images — and changes for all of them in one window (`../../references/tracker.md`). Replacing
  this machine's binary on its own is how a tracker forks. Explain the mismatch, point at that
  section, and run `install-tool` only if the user says the window is open. This is also why a
  mismatch while a bump is under way is expected rather than broken. If `bd_version` is unset
  (`warn`), suggest pinning it to the version this tracker's writers run.
- **`homebrew` / `duplicates` warned** — name what to remove (`brew uninstall beads`; the extra
  binary). Never remove anything without a yes: an extra `bd` may be one another context's
  `bd_bin` relies on — check every registered context's `bd_bin` before calling one redundant.
- **`tracker` failed** — usually the version: a `schema version mismatch` means this bd and the
  tracker disagree, so the fix is the version, never a migration. Anything else, show it.

### Step 5 — Re-check

After any install, re-run the presence check for the affected tools, `health`, the hook binary
check and the agent's `health`, and report the final state.

### Step 6 — Validate the context's config

Tools being present doesn't mean the context is well-formed. Every skill reads config as
`jq -r '.x // <default>'`, so a **typo'd key silently falls back to the default** — the setting
just quietly doesn't apply, with no error to explain why. Validate against the shipped schema:

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
VALIDATE="$BATON/scripts/validate-context.sh"
[ -n "$CTX" ] && "$VALIDATE" || echo "No context resolved — skipping config validation."
```

It picks `check-jsonschema` when installed and falls back to a dependency-free jq subset checker
otherwise; both are checked against each other in CI, so the fallback's verdicts are trustworthy.

Report its findings verbatim — each names the exact path (`naming.sesion_name: unknown key —
not in the schema (typo?)`). These are **reports, not auto-fixes**: a config file is the user's,
and a plausible-looking key might be something they added deliberately for their own tooling.
Offer to fix, and say what the corrected line would be.

If the context is valid, one line: `✅ context.yaml valid`.

### Step 7 — Check the cleanup teardown is guarded

A schema-valid config can still carry a dangerous hook. Contexts configured before baton 0.11.2
were seeded with a bare `tmux kill-session -t "$SESSION_NAME"` in `hooks.home.on_cleanup`, which
kills **the home session running the cleanup** when the name is empty (tmux reads an empty `-t`
as the current session) or when a stray `SESSION_NAME` in the home environment names it — and,
without `=`, prefix-matches some other session once its own has exited. Flag every teardown that
lacks the guards:

```bash
[ -n "$CTX" ] && jq -r '.hooks.home.on_cleanup // [] | .[]
  | select(test("kill-session") and (test("-t \"=\\$") | not))' <<<"$CTX"
```

For each line it prints, report it as `⚠️ hooks.home.on_cleanup: unguarded tmux teardown — can
kill the home session`, and offer the guarded rewrite, with the variable the old line targeted
(`$SESSION_NAME`, or `$SESSION_NAME_LEGACY` for the transitional second line) in all three
places:

```bash
[ -n "$SESSION_NAME" ] && [ "$SESSION_NAME" != "$([ -n "$TMUX_PANE" ] && tmux display-message -p -t "$TMUX_PANE" "#S" 2>/dev/null)" ] && tmux kill-session -t "=$SESSION_NAME" 2>/dev/null || true
```

As with Step 6, this is a report and an offer, never a silent edit: on a yes, rewrite that entry
in the context's `context.yaml` (single-quoted, as `baton:configure` seeds it), and commit it in
the workspace repo like any other config change. Why each guard is there:
`../../references/hooks.md` (`home.on_cleanup`).

Nothing printed (or no `on_cleanup` teardown at all) — no line; this check is silent when clean.

### See also

A tracker backend's tools being present and healthy doesn't mean the tracker is sound. Baton's own reads and
writes go through `scripts/tracker.sh`, which pins the tracker location per call — so the ambient
`BEADS_DIR` drift that used to bite is closed off for anything baton does. It is still live for
`bd` run by hand in the same shell. For that, plus `config.yaml` sync.remote verification and
init-vs-bootstrap safety, run **`baton:beads`** — the beads backend's own audit skill. It applies
only when `task_tracking.type` is `beads`; another backend would bring its own equivalent.
