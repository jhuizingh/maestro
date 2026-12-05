---
description: Open (or report) the PR for the current task — runs any context-specific hooks.worker.pre_pr hook, a documentation pass, then creates the PR through the forge seam (forge.sh change-create). The customizable pre-PR extension point. Never merges here (even for autonomous-safe leaves) — that's baton:finish's job. Refuses on a `pr-review` leaf: that PR belongs to its author.
argument-hint: "[title] [--draft]"
allowed-tools: Bash(*), Read, Edit
---

## baton:pr

### Step 1 — Resolve context + the leaf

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
FORGE="$BATON/scripts/forge.sh"
WS="$(jq -r '._workspace' <<<"$CTX")"
GUIDE="$WS/$(jq -r '.guidance // "guidance.md"' <<<"$CTX")"
```

`LEAF` = whatever the identity seam reports for this worktree; else proceed without a bead
reference (not every PR is tied to a tracked leaf):

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
IDENT="$BATON/scripts/task-identity.sh"
ID="$("$IDENT" --worktree "$PWD" --format env)" || ID=""   # capture first, then eval
eval "$ID"          # LEAF SLUG BR DIR SESSION_NAME SESSION_TITLE IDENTITY_SOURCE
```

That reads the identity carrier `baton:start` wrote into this worktree, falling back to the
legacy `<leaf>-<slug>` directory/branch shape for worktrees created before 0.5.0. **Never read a
bead id out of the branch name yourself** — `naming.branch` makes the branch free-form, so
`DOT-1234/some-description` may carry no id at all. A non-zero exit just means "no tracked leaf
here"; carry on without one.

Read `$GUIDE` and honor it.

`tracker.sh` is the one seam to the task tracker — `task_tracking.type` picks the backend behind
it, and it pins the tracker location per call, so nothing here needs `BEADS_DIR`. Never call `bd`
directly; the verb set is documented in `../../references/tracker.md`. `forge.sh` is the same
kind of seam to the forge that holds PRs (`integration.forge`, default GitHub): never call `gh`
directly; see `../../references/forge.md`.

If `LEAF` resolved, check its labels (`"$TRK" get "$LEAF" | jq -r '.labels[]'`) for
`autonomous-safe`. This
skill's own behavior barely changes either way — see Step 5 — but note it so the PR body/summary
you produce can mention it, and so you know `baton:finish` will handle the merge automatically
once checks are green rather than waiting for the user to ask. Never add the label here unless
the user in this session directs it, and then only with its provenance note — see
[Autonomous-safe tasks](../../README.md#autonomous-safe-tasks).

**A review task refuses here.** If the identity seam reported `TASK_KIND=review`, or the bead
carries the `pr-review` label, stop and say why: this worktree reviews somebody else's PR, the
branch is the author's, and opening or updating a PR from it is not ours to do. Nothing else in
this skill runs, including the `pre_pr` hooks. If the reviewer wants to propose changes, that is
a new ordinary task (`baton:start`) on a branch of our own, or a suggestion posted on the PR with
their explicit go-ahead.

### Step 2 — Already have an open PR?

```bash
git fetch origin --quiet
BR="$(git rev-parse --abbrev-ref HEAD)"    # a git ref, not an identity — the forge never parses it
PR="$("$FORGE" change-get "$BR")"; RC=$?   # 3 = this branch has no PR
[ "$RC" -eq 0 ] && jq -r '"\(.state) \(.url)"' <<<"$PR"
```

If one exists and is `open`, report its URL and stop — don't open a duplicate. (A `merged` or
`closed` result means the branch moved on since; treat as "no open PR" and continue, as for exit
3.) Exit 5 or 6 means the forge could not be asked (logged out, offline, `gh` not installed): say
so and stop, since a PR may already exist.

Then check there is actually something to open a PR *for*:

```bash
git rev-list --count "origin/HEAD..$BR" 2>/dev/null || git rev-list --count "origin/main..$BR"
```

If that's `0`, `change-create` will fail with "No commits between…" — but the interesting case is
the one where that's *correct*: a task whose work legitimately happened outside the repo (a REST
API against a live system, a cluster, an external service) has nothing to put in a PR and never
will. Don't manufacture a commit to have something to open. Say so and send the user to
`baton:finish`, which labels that shape `no-pr-needed` so cleanup stops waiting for a merge that
isn't coming. If instead the work simply isn't committed yet, say that — commit first, then re-run
this skill.

### Step 3 — Run worker.pre_pr hooks

Run each action in `hooks.worker.pre_pr` (from `$CTX`) — this is the customizable extension
point for whatever should happen before a PR opens: typechecks, lint, a changelog entry, a
project-specific check. Empty by default (scaffolded by `baton:configure`). If any action fails,
stop and report — don't open the PR over a failing gate unless the user overrides.

### Step 4 — Documentation pass

Follow the shared procedure in `../../references/doc-check.md` (resolve relative to
the baton root `$BATON` — `../../references/locating-baton.md` shows how it is found).
This is the earliest point to catch a stale
doc — the PR isn't open yet, so "same PR" is nearly free.

### Step 5 — Create the PR

Summarize the branch's commits (`git log main...HEAD --oneline`) and, if this is a baton leaf,
the bead's title/description, into a PR body. Use the skill's arguments as the title if any were given, else derive
one from the top commit or the bead title. Pass `--draft` through if it is among them.

```bash
"$FORGE" change-create --title "<title>" --body "<body>" ${DRAFT:+--draft} | jq -r .url
```

Report the resulting URL. Do not merge it here, even for an `autonomous-safe` leaf — merging is
`baton:finish`'s job (Step 7), since that's where check-run status is already tracked. For a
non-autonomous leaf, merging stays a separate, explicit step the user asks for.

### Step 6 — Move the branch's registry entry

If `LEAF` resolved, record on the task that this branch now has a PR:

```bash
PR_NUM="$("$FORGE" change-get "$BR" 2>/dev/null | jq -r '.number // empty')"
[ -n "$LEAF" ] && "$TRK" update-branch "$LEAF" "$BR" status=pr-open ${PR_NUM:+pr="$PR_NUM"}
# Declared state (references/declared-state.md): the work is out for review. Best-effort.
PR_ON=""; [ -n "$PR_NUM" ] && PR_ON="PR #$PR_NUM"
# Exit 4 (the backend has no `state` verb) is skipped silently; a real failure is reported.
if [ -n "$LEAF" ]; then
  SERR="$("$TRK" state "$LEAF" waiting-on-review ${PR_ON:+--on} ${PR_ON:+"$PR_ON"} 2>&1 >/dev/null)"; SRC=$?
  [ "$SRC" -eq 0 ] || [ "$SRC" -eq 4 ] || { [ -n "$SERR" ] && printf '%s\n' "$SERR" >&2
    echo "baton:pr: could not set the declared state of $LEAF (carrying on)"; }
fi
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
TS="$BATON/scripts/tracker-sync.sh"
# The state directory (references/state.md): the change's identity, for readers. Best-effort.
CHG="$("$FORGE" change-get "$BR" 2>/dev/null)" || CHG=""
CNAME="$(jq -r .name <<<"$CTX")"
if [ -n "$LEAF" ] && [ -n "$CHG" ]; then
  "$BATON/hooks/run" state write --context "$CNAME" --leaf "$LEAF" \
    --step pr --detail "opened #$PR_NUM" \
    --change "$(jq -c --arg t "$(date -u +%Y-%m-%dT%H:%M:%SZ)" '{forge, repo, number, url, opened_at: $t}' <<<"$CHG")" \
    >/dev/null || echo "baton:pr: could not write the state directory (carrying on)"
fi
[ -n "$LEAF" ] && [ -x "$TS" ] && "$TS" push
```

The push carries the update to the tracker's remote. It exits 0 whatever happens and prints one
line only when there is something to say (no remote configured, or the push failed) — relay it.
See "Keeping a tracker in step with its remote" in `../../references/tracker.md`.

`baton:start` recorded the branch against the task; this moves its status from `open` to
`pr-open` and attaches the PR number. The registry is an append-only log folded on read, so this
is a partial update — it touches only the two fields it names and leaves the worktree path and
creation time alone.

**Not fatal if it fails.** Say so and carry on: the PR exists either way, and `baton:finish`
writes the terminal status. A tracker hiccup must never be why a PR does not get reported.
Nothing downstream reads `status=pr-open` to decide anything — readiness comes from the fields
`baton:finish` writes — so a lost update here costs provenance, not correctness.

Skip this entirely when Step 2 found an already-open PR and stopped — nothing changed, so
there's nothing to record.
