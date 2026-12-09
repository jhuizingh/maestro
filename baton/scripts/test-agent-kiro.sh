#!/usr/bin/env bash
# baton — tests for the kiro agent backend, scripts/agent/kiro.sh, through scripts/agent.sh, and
# its sessions backend, scripts/sessions/kiro.sh.
#
# What is pinned, and why:
#
#   LAUNCHING.     kiro-cli chat --v3 --trust-workspace: the engine is implicit otherwise, and every
#                  worktree is a folder kiro has never trusted. Unattended is --trust-all-tools.
#                  Both roles get a first prompt naming the kiro skill (baton-x, not baton:x).
#   THE INSTALL.   A power whose skills are baton-<x> with `name: baton-<x>` (kiro requires the
#                  name to equal the folder) and no baton:<skill> left in any text; the hooks file
#                  running this baton's hooks/run; the locate pointer. Idempotent. Refused from a
#                  linked worktree or a non-git copy, since the pointer and hooks would outlive it.
#   UPDATE.        git pull only on a clean default branch; a reinstall either way.
#   HEALTH.        Each thing the install writes is checked against what install would write.
#   FRESHNESS.     INSTALLED is the power; LATEST is origin's default branch, never the checkout.
#   SESSIONS.      Live = the lease's pid is running. Status is never guessed.
#   SKILL TEXT.    No skill relies on $ARGUMENTS, which kiro leaves literal, and no description is
#                  over 1024 characters, past which kiro silently drops the skill (the install
#                  refuses one).
#
# Hermetic: `kiro-cli` is a stub on PATH, HOME is a temp dir, and the baton installed is a copy of
# this one in a temp git clone. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
for f in "$HERE/agent.sh" "$HERE/agent/kiro.sh" "$HERE/sessions/kiro.sh"; do [ -r "$f" ] || { echo "not found: $f" >&2; exit 2; }; done
for t in jq git perl; do command -v "$t" >/dev/null 2>&1 || { echo "$t is required" >&2; exit 2; }; done

TMP="$(mktemp -d)"; TMP="$(cd -P "$TMP" && pwd)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }
_not() { case "$2" in *"$3"*) _bad "$1" "'$2' contains '$3'" ;; *) _ok "$1" ;; esac; }

unset BATON_CONTEXT BATON_WORKSPACES CLAUDE_PLUGIN_ROOT XDG_CONFIG_HOME XDG_DATA_HOME KIRO_HOME BATON_SESSIONS_TYPE
export HOME="$TMP/home"; mkdir -p "$HOME"
export BATON_REGISTRY="$TMP/no-registry.yaml"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
KH="$HOME/.kiro"

STUBBIN="$TMP/bin"; mkdir -p "$STUBBIN"
cat >"$STUBBIN/kiro-cli" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$STUB_LOG"
KH="${KIRO_HOME:-$HOME/.kiro}"
case "$1" in
  --version) echo "kiro-cli 3.8.1" ;;
  whoami) exit "${STUB_WHOAMI:-0}" ;;
  powers)
    [ "$2" = install ] || exit 1
    n="$(jq -r .name "$3/plugin.json")"
    verb=Installed; [ -d "$KH/powers/installed/$n" ] && verb=Updated
    rm -rf "$KH/powers/installed/$n"; mkdir -p "$KH/powers/installed"
    cp -R "$3" "$KH/powers/installed/$n" && echo "$verb power \"$n\"" ;;
  *) exit 1 ;;
esac
STUB
chmod +x "$STUBBIN/kiro-cli"
export PATH="$STUBBIN:$PATH" STUB_LOG="$TMP/kiro.log"
# The baton-hook binary, stubbed: `state sessions` prints $STUB_STATE, or fails with $STUB_STATE_RC.
HOOKBIN="$TMP/hookbin"; mkdir -p "$HOOKBIN"
cat >"$HOOKBIN/baton-hook" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"state sessions"*) [ "${STUB_STATE_RC:-0}" = 0 ] || exit "$STUB_STATE_RC"; printf '%s\n' "${STUB_STATE:-[]}" ;;
  *"state read"*) printf '%s\n' "${STUB_READ:-[]}" ;;
  *) exit 1 ;;
esac
STUB
chmod +x "$HOOKBIN/baton-hook"
export BATON_HOOK_BIN="$HOOKBIN/baton-hook"

CTX='{"name":"work","task_tracking":{"dir":"/x"},"agent":{"type":"kiro"}}'
A="$HERE/agent.sh"

# =============================================================================================
echo "launch-argv and resume-argv"

_eq "worker: chat --v3 --trust-workspace, then baton-resume" \
    "$("$A" --context - launch-argv --role worker <<<"$CTX")" \
    '{"argv":["kiro-cli","chat","--v3","--trust-workspace","run baton-resume"],"args":["--v3","--trust-workspace"],"prefix":[]}'
_eq "home: baton-session-start" \
    "$("$A" --context - launch-argv --role home <<<"$CTX" | jq -r '.argv[-1]')" "run baton-session-start"
_eq "unattended is --trust-all-tools" \
    "$("$A" --context - launch-argv --role worker --unattended <<<"$CTX" | jq -c .args)" \
    '["--v3","--trust-workspace","--trust-all-tools"]'
_eq "--prompt replaces the default" \
    "$("$A" --context - launch-argv --role worker --prompt "hi there" <<<"$CTX" | jq -r '.argv[-1]')" "hi there"
_eq "agent.kiro.agent and .model become flags" \
    "$("$A" --context - launch-argv --role worker <<<'{"agent":{"type":"kiro","kiro":{"agent":"dev","model":"claude-sonnet-5.5"}}}' | jq -c .args)" \
    '["--v3","--trust-workspace","--agent","dev","--model","claude-sonnet-5.5"]'
_eq "--dir puts the launch step and BATON_SESSION_DIR in front; --format sh quotes the prompt" \
    "$("$A" --context - launch-argv --role worker --dir /w/x --format sh <<<"$CTX")" \
    "$ROOT/hooks/run launch --agent kiro --dir /w/x -- env BATON_SESSION_DIR=/w/x kiro-cli chat --v3 --trust-workspace 'run baton-resume'"
_eq "resume: --resume-id, trusting the folder again" \
    "$("$A" --context - resume-argv sess_1 <<<"$CTX" | jq -c .argv)" \
    '["kiro-cli","chat","--trust-workspace","--resume-id","sess_1"]'
"$A" --context - resume-argv --x <<<"$CTX" >/dev/null 2>&1; _eq "resume: a flag for an id → exit 1" "$?" 1
"$A" --context - launch-argv --role boss <<<"$CTX" >/dev/null 2>&1; _eq "an unknown role → exit 1" "$?" 1

# =============================================================================================
echo "capabilities and skill-ref"

_eq "capabilities" "$("$A" --context - capabilities <<<"$CTX" | jq -c '[.background_agents, .scheduler, .hook_context_format, .shell_tool_names, .modal_ask_tools]')" \
    '[false,false,"stdout",["execute_bash"],[]]'
_eq "skill-ref" "$("$A" --context - skill-ref finish <<<"$CTX")" "baton-finish"

# =============================================================================================
echo "install"

# An origin, and a primary clone of it holding a copy of this baton.
SRC="$TMP/src"; mkdir -p "$SRC"; git init -q -b main "$SRC"
cp -R "$ROOT" "$SRC/baton"
git -C "$SRC" add -A && git -C "$SRC" commit -qm init
git clone -q "$SRC" "$TMP/maestro"
B="$TMP/maestro/baton"; BA="$B/scripts/agent.sh"
VER="$(jq -r .version "$B/.claude-plugin/plugin.json")"
POWER="$KH/powers/installed/baton"

OUT="$("$BA" --type kiro install 2>&1)"; RC=$?
_eq "install → exit 0" "$RC" 0
_has "…ran kiro-cli powers install" "$(cat "$STUB_LOG")" "powers install $HOME/.local/share/baton/kiro-power/baton"
_eq "power manifest: schema, name, version" \
    "$(jq -c '[."$schema", .name, .version]' "$POWER/plugin.json")" \
    "[\"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json\",\"baton\",\"$VER\"]"
_eq "power manifest keys are ones kiro accepts" \
    "$(jq -r 'keys - ["$schema","name","displayName","version","description","author","homepage","repository","license","keywords","extensions"] | length' "$POWER/plugin.json")" 0
NSK="$(ls -d "$B"/skills/*/ | wc -l | tr -d ' ')"
_eq "every skill, as baton-<x>" "$(ls -d "$POWER"/skills/baton-*/ | wc -l | tr -d ' ')" "$NSK"
BADNAME=""
for d in "$POWER"/skills/*/; do
  n="$(basename "$d")"
  [ "$(sed -n 2p "$d/SKILL.md")" = "name: $n" ] && [ "$(head -1 "$d/SKILL.md")" = "---" ] || BADNAME="$BADNAME $n"
  [ "$(awk 'NR>1 && /^---$/ {exit} /^name:/ {c++} END {print c+0}' "$d/SKILL.md")" = 1 ] || BADNAME="$BADNAME $n(2)"
done
_eq "each SKILL.md opens with name: <its folder>" "${BADNAME:-none}" none
ALT="$(cd "$B/skills" && ls -d */ | tr -d / | paste -sd'|' -)"
LEFT="$(grep -rEn "baton:($ALT)([^a-z0-9-]|\$)" "$POWER" | head -3)"
_eq "no baton:<skill> left in the power" "${LEFT:-none}" none
_has "references renamed too" "$(cat "$POWER/references/agent.md")" "baton-session-start"
[ -f "$POWER/references/tracker.md" ] && [ -f "$POWER/README.md" ] && _ok "references/ and README.md ship, so relative links resolve" \
  || _bad "references/ and README.md ship" "missing"
_has "…and non-skill text is left alone" "$(grep -h 'cannot locate plugin scripts' "$POWER/skills/baton-start/SKILL.md" | head -1)" "baton: cannot locate"
HK="$KH/hooks/baton.json"
_eq "hooks file: SessionStart, UserPromptSubmit, PreToolUse on execute_bash" \
    "$(jq -c '[.version, (.hooks[] | select(.action.command | endswith(" event") | not) | [.trigger, (.matcher // ""), .action.command])]' "$HK")" \
    "[\"v1\",[\"SessionStart\",\"\",\"$B/hooks/run kiro session-start\"],[\"UserPromptSubmit\",\"\",\"$B/hooks/run kiro session-start\"],[\"PreToolUse\",\"execute_bash\",\"$B/hooks/run kiro pre-tool\"]]"
_eq "hooks file: the state events, on every tool, and not PermissionRequest or PostToolUse" \
    "$(jq -c '[.hooks[] | select(.action.command == "'"$B"'/hooks/run kiro event") | [.trigger, (.matcher // "")]]' "$HK")" \
    '[["UserPromptSubmit",""],["SessionStart",""],["PreToolUse",""],["Stop",""],["SessionEnd",""]]'
_eq "locate pointer → the clone's baton" "$(cat "$HOME/.config/baton/root")" "$B"
_has "warns that --trust-all-tools still asks" "$OUT" "kiro-cli settings chat.disableTrustAllConfirmation true"

mkdir -p "$KH/settings"; echo '{"chat.disableTrustAllConfirmation": true}' >"$KH/settings/cli.json"
OUT="$("$BA" --type kiro install 2>&1)"; RC=$?
_eq "a second install → exit 0" "$RC" 0
_has "…leaves the hooks file alone" "$OUT" "hooks: unchanged"
_has "…and the pointer" "$OUT" "locate pointer: unchanged"
_not "…and no trust-all note once it is accepted" "$OUT" "disableTrustAllConfirmation"

# Refusals.
git -C "$TMP/maestro" worktree add -q "$TMP/wt" -b side
OUT="$("$TMP/wt/baton/scripts/agent.sh" --type kiro install 2>&1)"; RC=$?
_eq "from a linked worktree → exit 1" "$RC" 1
_has "…saying why" "$OUT" "linked git worktree"
_eq "…and the pointer is untouched" "$(cat "$HOME/.config/baton/root")" "$B"
cp -R "$ROOT" "$TMP/loose"
OUT="$("$TMP/loose/scripts/agent.sh" --type kiro install 2>&1)"; RC=$?
_eq "from a copy outside git → exit 1" "$RC" 1
_has "…saying to clone" "$OUT" "git clone"
OUT="$(PATH=/usr/bin:/bin "$BA" --type kiro install 2>&1)"; RC=$?
_eq "without kiro-cli → exit 1" "$RC" 1
LONG="$(printf 'x%.0s' $(seq 1 1100))"
perl -pi -e 's/^description: .*/description: '"$LONG"'/' "$B/skills/whereami/SKILL.md"
OUT="$("$BA" --type kiro install 2>&1)"; RC=$?
_eq "a skill description over 1024 characters → exit 1" "$RC" 1
_has "…naming the skill and its length" "$OUT" "whereami (1100)"
git -C "$TMP/maestro" checkout -q -- baton/skills/whereami/SKILL.md

# =============================================================================================
echo "health"

H="$("$BA" --type kiro health)"
_eq "all ok after install" "$(jq -c '[.checks[] | [.name, .status]]' <<<"$H")" \
    '[["kiro-cli","ok"],["login","ok"],["power","ok"],["hooks","ok"],["pointer","ok"],["trust-all","ok"]]'
_eq "not signed in → login fails, fix kiro-cli login" \
    "$(STUB_WHOAMI=1 "$BA" --type kiro health | jq -c '.checks[] | select(.name == "login") | [.status, .fix]')" '["fail","kiro-cli login"]'
jq '.version = "0.0.1"' "$POWER/plugin.json" >"$TMP/p" && mv "$TMP/p" "$POWER/plugin.json"
_eq "an older power → warn, fix update" \
    "$("$BA" --type kiro health | jq -c '.checks[] | select(.name == "power") | [.status, .fix]')" '["warn","agent.sh update"]'
echo '{"version":"v1","hooks":[]}' >"$HK"
_eq "a hooks file that does not run this baton → fail" \
    "$("$BA" --type kiro health | jq -r '.checks[] | select(.name == "hooks") | .status')" fail
echo /elsewhere >"$HOME/.config/baton/root"
_eq "a pointer naming another baton → fail" \
    "$("$BA" --type kiro health | jq -r '.checks[] | select(.name == "pointer") | .status')" fail
rm -f "$KH/settings/cli.json"
_eq "trust-all not accepted → warn, with the setting as the fix" \
    "$("$BA" --type kiro health | jq -c '.checks[] | select(.name == "trust-all") | [.status, .fix]')" \
    '["warn","kiro-cli settings chat.disableTrustAllConfirmation true"]'
_eq "without kiro-cli → fail, login skipped" \
    "$(PATH=/usr/bin:/bin "$BA" --type kiro health | jq -c '[.checks[0:2][] | .status]')" '["fail","skip"]'

# =============================================================================================
echo "update"

jq '.version = "9.9.9"' "$SRC/baton/.claude-plugin/plugin.json" >"$TMP/p" && mv "$TMP/p" "$SRC/baton/.claude-plugin/plugin.json"
git -C "$SRC" commit -qam bump
OUT="$("$BA" --type kiro update 2>&1)"; RC=$?
_eq "update → exit 0" "$RC" 0
_has "…pulled the clone" "$OUT" "baton $VER → 9.9.9"
_eq "…and reinstalled the power" "$(jq -r .version "$POWER/plugin.json")" "9.9.9"
_eq "…and repaired the hooks file" "$(jq -r '.hooks | length' "$HK")" 8
_eq "…and the pointer" "$(cat "$HOME/.config/baton/root")" "$B"
echo x >>"$B/README.md"
jq '.version = "9.9.10"' "$SRC/baton/.claude-plugin/plugin.json" >"$TMP/p" && mv "$TMP/p" "$SRC/baton/.claude-plugin/plugin.json"
git -C "$SRC" commit -qam bump2
OUT="$("$BA" --type kiro update 2>&1)"
_has "a dirty clone is not pulled" "$OUT" "it has local changes"
_eq "…but is reinstalled" "$(jq -r .version "$POWER/plugin.json")" "9.9.9"
git -C "$TMP/maestro" checkout -q README.md 2>/dev/null; git -C "$TMP/maestro" checkout -q baton/README.md 2>/dev/null
git -C "$TMP/maestro" checkout -q -b feature
OUT="$("$BA" --type kiro update 2>&1)"
_has "a clone on another branch is not pulled" "$OUT" "it is on feature, not main"

# =============================================================================================
echo "freshness"

# Here: the clone is on `feature`, the power is 9.9.9, and origin's main is at 9.9.10.
F="$("$BA" --type kiro freshness)"
_eq "behind origin's default branch → update-available, running = installed" \
    "$(jq -c '[.state, .running, .installed, .latest, .action]' <<<"$F")" '["update-available","9.9.9","9.9.9","9.9.10","update"]'
_eq "…with the clone's own update command" "$(jq -r .command <<<"$F")" "$B/scripts/agent.sh --type kiro update"
_has "…and warns that the clone is parked on a branch" "$(jq -r '.warnings[0]' <<<"$F")" "is on 'feature', not main"
git -C "$TMP/maestro" checkout -q main
"$BA" --type kiro update >/dev/null 2>&1
F="$("$BA" --type kiro freshness --no-fetch)"
_eq "after the update → current, no warnings" "$(jq -c '[.state, .installed, .latest, .warnings]' <<<"$F")" '["current","9.9.10","9.9.10",[]]'
_eq "--format env" "$("$BA" --type kiro freshness --no-fetch --format env | grep PLUGIN_STATE)" "export PLUGIN_STATE='current'"
mv "$POWER" "$TMP/power.bak"
_eq "no power → not-installed, with the install command" \
    "$("$BA" --type kiro freshness --no-fetch | jq -c '[.state, .command]')" "[\"not-installed\",\"$B/scripts/agent.sh --type kiro install\"]"
mv "$TMP/power.bak" "$POWER"
git -C "$TMP/maestro" remote set-head origin -d
_eq "no origin default branch → unknown, never current" \
    "$("$BA" --type kiro freshness --no-fetch | jq -c '[.state, .action, (.warnings[0] | test("remote set-head"))]')" '["unknown","investigate",true]'
git -C "$TMP/maestro" remote set-head origin main
_eq "--running is accepted and changes nothing: running is installed, never drifting" \
    "$("$BA" --type kiro freshness --no-fetch --running /some/other/root | jq -r '.running_drift')" "$("$BA" --type kiro freshness --no-fetch | jq -r '.running_drift')"
"$BA" --type kiro freshness --bogus >/dev/null 2>&1; _eq "an unknown argument → exit 1" "$?" 1

# =============================================================================================
echo "sessions"

L="$KH/session-leases"; mkdir -p "$L" "$KH/sessions/abc/sess_live"
sleep 30 & LIVE=$!
bash -c 'exit 0' & DEAD=$!; wait "$DEAD"
printf '{"v":1,"pid":%s}' "$LIVE" >"$L/sess_live.lease"
printf '{"v":1,"pid":%s}' "$DEAD" >"$L/sess_dead.lease"
printf '{"v":1,"pid":%s}' "$LIVE" >"$L/sess_bare.lease"
echo '{"id":"sess_live","title":"Fix it","workspacePaths":["/w/x"],"status":"idle"}' >"$KH/sessions/abc/sess_live/session.json"
S="$("$A" --context - sessions <<<"$CTX")"; RC=$?
_eq "sessions → exit 0" "$RC" 0
_eq "live leases only; title and directory from session.json; status unknown" \
    "$(jq -c 'sort_by(.id)' <<<"$S")" \
    '[{"id":"sess_bare","name":null,"cwd":"","status":"unknown","waiting_for":null,"leaf":null,"context":null},{"id":"sess_live","name":"Fix it","cwd":"/w/x","status":"unknown","waiting_for":null,"leaf":null,"context":null}]'
_eq "a lease is placed on the task whose record's worktree holds its directory" \
    "$(STUB_READ='[{"context":"k","tasks":[{"leaf":"k-1","worktree":"/w/x"}]}]' "$A" --context - sessions <<<"$CTX" | jq -c 'sort_by(.id) | map(.leaf)')" \
    '[null,"k-1"]'
export STUB_STATE='[{"id":"sess_live","name":"jbh-2","cwd":"/w/x","status":"waiting","waiting_for":"question: Which?"},{"id":"sess_st","cwd":"/w/y","status":"idle"}]'
_eq "the state directory wins for a session both know; leases it lacks are added" \
    "$("$A" --context - sessions <<<"$CTX" | jq -c 'sort_by(.id) | map([.id, .status, .name])')" \
    '[["sess_bare","unknown",null],["sess_live","waiting","jbh-2"],["sess_st","idle",null]]'
_eq "the state directory unreadable: the leases alone" \
    "$(STUB_STATE_RC=1 "$A" --context - sessions <<<"$CTX" 2>/dev/null | jq -c 'map(.id) | sort')" '["sess_bare","sess_live"]'
_eq "BATON_SESSIONS_TYPE picks one backend" \
    "$(BATON_SESSIONS_TYPE=state "$A" --context - sessions <<<"$CTX" | jq -c 'map(.id)')" '["sess_live","sess_st"]'
unset STUB_STATE
kill "$LIVE" 2>/dev/null; wait "$LIVE" 2>/dev/null
_eq "no live session → []" "$("$A" --context - sessions <<<"$CTX")" "[]"
rm -rf "$L"
_eq "no lease directory → []" "$("$A" --context - sessions <<<"$CTX")" "[]"
STUB_STATE_RC=1 "$A" --context - sessions <<<"$CTX" >/dev/null 2>&1; RC=$?
_eq "no lease directory, state unreadable → still [] from the leases" "$RC" 0

# =============================================================================================
echo "skill text"

LEFT="$(grep -rln '\$ARGUMENTS' "$ROOT/skills" | sed "s|$ROOT/||")"
_eq "no skill relies on \$ARGUMENTS (kiro leaves it literal)" "${LEFT:-none}" none
LEFT="$(for d in "$ROOT"/skills/*/; do
  perl -CSD -ne 'if ($.>1 && /^---$/) { exit } if (/^description:\s*(.*)$/) { print length($1), "\n"; exit }' "$d/SKILL.md" \
    | awk -v s="$(basename "$d")" '$1 > 1024 { print s }'
done)"
_eq "every skill description fits kiro's 1024 characters" "${LEFT:-none}" none

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
