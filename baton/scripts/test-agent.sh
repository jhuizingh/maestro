#!/usr/bin/env bash
# baton — tests for the agent seam: scripts/agent.sh and scripts/agent/claude-code.sh. The kiro
# backend has its own file, test-agent-kiro.sh.
#
# What is pinned, and why:
#
#   NO BEHAVIOUR CHANGE.  With no `agent` block, or `type: claude-code`, the commands baton launches
#                         are the ones it ran before the seam: `claude [--dangerously-skip-
#                         permissions]`, a home session's `run baton:session-start` prompt, and no
#                         prompt for a worker. AGENT_ARGS stays the bare flag string the tmuxinator
#                         launcher splits on whitespace.
#   THE LAUNCH OBJECT.    Callers run `argv` as-is, so agent.sh refuses to pass on anything but a
#                         well-formed one, and its `--format sh` line must re-split to exactly
#                         `argv`, quotes and spaces included.
#   SELECTION.            --type, then agent.type, then claude-code; an unknown or malformed type
#                         is an error, never a silent fallback. The schema's enum must list exactly
#                         the backends that exist.
#
# Hermetic: `claude` is a stub on PATH, HOME is a temp dir, and no context resolves unless a test
# hands one over. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
AGENT="$HERE/agent.sh"
SCHEMA="$ROOT/references/context.schema.json"
for f in "$AGENT" "$HERE/agent/claude-code.sh" "$SCHEMA"; do [ -r "$f" ] || { echo "not found: $f" >&2; exit 2; }; done
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }

# A clean environment: no context resolves, and `claude` is the stub.
unset BATON_CONTEXT BATON_WORKSPACES CLAUDE_PLUGIN_ROOT XDG_CONFIG_HOME
export HOME="$TMP/home"; mkdir -p "$HOME"
export BATON_REGISTRY="$TMP/no-registry.yaml"
STUBBIN="$TMP/bin"; mkdir -p "$STUBBIN"
cat >"$STUBBIN/claude" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$STUB_LOG"
case "$*" in
  "plugins marketplace list") [ -n "${STUB_HAS_MAESTRO:-}" ] && printf '  ❯ maestro\n    Source: GitHub (x/maestro)\n'; printf '  ❯ maestro-extras\n' ;;
  "plugins marketplace update maestro") echo "updated marketplace" ;;
  "plugins install baton@maestro") echo "installed baton@maestro" ;;
  "plugins update baton@maestro") echo "baton@maestro is up to date" ;;
  "agents --json") echo '[{"sessionId":"s1","name":"n","cwd":"/w","status":"busy"}]' ;;
  "--version") echo "9.9.9 (Claude Code)" ;;
esac
exit 0
STUB
chmod +x "$STUBBIN/claude"
export PATH="$STUBBIN:$PATH" STUB_LOG="$TMP/claude.log"
# The baton-hook binary, stubbed: `state sessions` prints $STUB_STATE (the state directory's
# sessions), or fails with $STUB_STATE_RC. hooks/run picks it up from BATON_HOOK_BIN.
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
unset BATON_SESSIONS_TYPE XDG_STATE_HOME
# PATH with every directory holding <tool> left out (a real baton-hook may be installed).
_path_without() { local d out=""; local IFS=:
  for d in $PATH; do [ -x "$d/$1" ] || out="${out:+$out:}$d"; done; printf '%s' "$out"; }

CTX_NONE='{"name":"one","task_tracking":{"dir":"/x"}}'
CTX_CC='{"name":"one","task_tracking":{"dir":"/x"},"agent":{"type":"claude-code","claude-code":{"k":1}}}'

# A command line printed by --format sh, re-split by a real shell, one word per line.
_resplit() { bash -c 'eval "set -- $1"; printf "%s\n" "$@"' _ "$1"; }

# =============================================================================================
echo "launch-argv: claude-code, unchanged from before the seam"

_eq "worker, unattended" \
    "$("$AGENT" --context - launch-argv --role worker --unattended <<<"$CTX_NONE")" \
    '{"argv":["claude","--dangerously-skip-permissions"],"args":["--dangerously-skip-permissions"],"prefix":[]}'
_eq "worker, attended: no flags and no prompt" \
    "$("$AGENT" --context - launch-argv --role worker <<<"$CTX_CC")" '{"argv":["claude"],"args":[],"prefix":[]}'
_eq "home: the session-start prompt, never in args" \
    "$("$AGENT" --context - launch-argv --role home --unattended <<<"$CTX_CC")" \
    '{"argv":["claude","--dangerously-skip-permissions","run baton:session-start"],"args":["--dangerously-skip-permissions"],"prefix":[]}'
_eq "--prompt replaces the role's prompt" \
    "$("$AGENT" --context - launch-argv --role home --prompt 'say hi' <<<"$CTX_CC" | jq -c .argv)" '["claude","say hi"]'
_eq "a worker can be given a prompt" \
    "$("$AGENT" --context - launch-argv --role worker --prompt 'go' <<<"$CTX_CC" | jq -c .argv)" '["claude","go"]'
_eq "AGENT_ARGS as start builds it is the bare flag" \
    "$("$AGENT" --context - launch-argv --role worker --unattended <<<"$CTX_CC" | jq -r '.args | join(" ")')" \
    "--dangerously-skip-permissions"
_eq "with no context at all, the default is claude-code" \
    "$(cd "$TMP" && "$AGENT" launch-argv --role worker | jq -c .argv)" '["claude"]'

"$AGENT" --context - launch-argv <<<"$CTX_CC" >/dev/null 2>&1; _eq "no --role → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role boss <<<"$CTX_CC" >/dev/null 2>&1; _eq "an unknown role → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role home --bogus <<<"$CTX_CC" >/dev/null 2>&1; _eq "an unknown argument → exit 1" "$?" 1

# =============================================================================================
echo "launch-argv --dir and --format"

D="$TMP/work tree/it's"
RUN="$ROOT/hooks/run"
_eq "--dir puts the launch step and BATON_SESSION_DIR in front of argv, as prefix, not in args; record is the step alone" \
    "$("$AGENT" --context - launch-argv --role worker --dir "$D" --unattended <<<"$CTX_CC")" \
    "$(jq -cn --arg d "$D" --arg r "$RUN" '[$r,"launch","--agent","claude-code","--dir",$d,"--","env","BATON_SESSION_DIR="+$d] as $p
       | {argv:($p+["claude","--dangerously-skip-permissions"]),args:["--dangerously-skip-permissions"],prefix:$p,
          record:[$r,"launch","--agent","claude-code","--dir",$d,"--record-only"]}')"
_eq "no --dir, no record" \
    "$("$AGENT" --context - launch-argv --role worker <<<"$CTX_CC" | jq -c 'has("record")')" false
"$AGENT" --context - launch-argv --role worker --dir rel/path <<<"$CTX_CC" >/dev/null 2>&1
_eq "a relative --dir → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role worker --dir "" <<<"$CTX_CC" >/dev/null 2>&1
_eq "an empty --dir → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role worker --format yaml <<<"$CTX_CC" >/dev/null 2>&1
_eq "an unknown --format → exit 1" "$?" 1

_eq "--format sh quotes only what needs it" \
    "$("$AGENT" --context - launch-argv --role home --dir /w/x --unattended --format sh <<<"$CTX_CC")" \
    "$RUN launch --agent claude-code --dir /w/x -- env BATON_SESSION_DIR=/w/x claude --dangerously-skip-permissions 'run baton:session-start'"
for P in "it's here" 'a "b" $HOME `x` \n; rm -rf /' ''; do
  JSON="$("$AGENT" --context - launch-argv --role home --dir "$D" --prompt "$P" <<<"$CTX_CC")"
  LINE="$("$AGENT" --context - launch-argv --role home --dir "$D" --prompt "$P" --format sh <<<"$CTX_CC")"
  _eq "--format sh re-splits to exactly argv (prompt: '$P')" "$(_resplit "$LINE")" "$(jq -r '.argv[]' <<<"$JSON")"
done
if command -v zsh >/dev/null 2>&1; then
  LINE="$("$AGENT" --context - launch-argv --role home --dir "$D" --prompt "it's \$HOME" --format sh <<<"$CTX_CC")"
  _eq "--format sh re-splits the same under zsh" \
      "$(zsh -c 'eval "set -- $1"; printf "%s\n" "$@"' _ "$LINE")" "$(_resplit "$LINE")"
fi

# =============================================================================================
echo "resume-argv"

_eq "an id" "$("$AGENT" --context - resume-argv 0f1e-2d <<<"$CTX_CC")" '{"argv":["claude","--resume","0f1e-2d"],"args":[],"prefix":[]}'
_eq "with --dir" "$("$AGENT" --context - resume-argv 0f1e --dir /w <<<"$CTX_CC" | jq -c .argv)" \
    "$(jq -cn --arg r "$RUN" '[$r,"launch","--agent","claude-code","--dir","/w","--","env","BATON_SESSION_DIR=/w","claude","--resume","0f1e"]')"
"$AGENT" --context - resume-argv <<<"$CTX_CC" >/dev/null 2>&1; _eq "no id → exit 1" "$?" 1
"$AGENT" --context - resume-argv --resume <<<"$CTX_CC" >/dev/null 2>&1; _eq "a flag for an id → exit 1" "$?" 1

# =============================================================================================
echo "capabilities, skill-ref, sessions, health"

CAPS="$("$AGENT" --context - capabilities <<<"$CTX_CC")"
_eq "capabilities" "$(jq -c '[.background_agents, .scheduler, .hook_context_format, .shell_tool_names, .modal_ask_tools]' <<<"$CAPS")" \
    '[true,true,"json",["Bash"],["AskUserQuestion"]]'
_eq "skill-ref" "$("$AGENT" --context - skill-ref finish <<<"$CTX_CC")" "baton:finish"
"$AGENT" --context - skill-ref 'x; rm' <<<"$CTX_CC" >/dev/null 2>&1; _eq "skill-ref refuses a non-name" "$?" 1
export STUB_STATE='[{"id":"s9","name":"jbh-1","cwd":"/wt","status":"waiting","waiting_for":"permission: Bash","leaf":"jbh-1"}]'
_eq "sessions: baton's state directory, normalised" "$("$AGENT" --context - sessions <<<"$CTX_CC")" \
    '[{"id":"s9","name":"jbh-1","cwd":"/wt","status":"waiting","waiting_for":"permission: Bash","leaf":"jbh-1","context":null}]'
: >"$STUB_LOG"; "$AGENT" --context - sessions <<<"$CTX_CC" >/dev/null
_eq "sessions: claude is not asked" "$(cat "$STUB_LOG")" ""
_eq "sessions: no agent block reads the state directory too" "$("$AGENT" --context - sessions <<<"$CTX_NONE" | jq -c 'map(.id)')" '["s9"]'
STUB_STATE_RC=1 "$AGENT" --context - sessions <<<"$CTX_CC" >/dev/null 2>&1; _eq "sessions: the reader fails → exit 1" "$?" 1
OUT="$(BATON_HOOK_BIN="$TMP/none" PATH="$(_path_without baton-hook)" HOME="$TMP/nohome" "$AGENT" --context - sessions <<<"$CTX_CC" 2>&1)"; RC=$?
_eq "sessions: no baton-hook binary → exit 1, never []" "$RC" 1
_has "  … and says why" "$OUT" "not installed"
_eq "sessions: BATON_SESSIONS_TYPE=claude-code still reads claude agents --json" \
    "$(BATON_SESSIONS_TYPE=claude-code "$AGENT" --context - sessions <<<"$CTX_CC")" \
    '[{"id":"s1","name":"n","cwd":"/w","status":"working","waiting_for":null,"leaf":null,"context":null}]'
_eq "sessions: an unplaced session is placed by the task record whose worktree holds its cwd" \
    "$(STUB_READ='[{"context":"c","tasks":[{"leaf":"c-1","worktree":"/w"},{"leaf":"c-2","worktree":"/wx"}]}]' \
       BATON_SESSIONS_TYPE=claude-code "$AGENT" --context - sessions <<<"$CTX_CC" | jq -c 'map([.leaf, .context])')" \
    '[["c-1","c"]]'
unset STUB_STATE
export CLAUDE_CONFIG_DIR="$TMP/claude-config"; mkdir -p "$CLAUDE_CONFIG_DIR/plugins"
_eq "health: the claude binary" "$("$AGENT" --context - health <<<"$CTX_CC" | jq -c '[.checks[] | [.name, .status]]')" \
    '[["claude","ok"]]'
jq -n '{plugins: {"fermata@maestro": [{scope: "user", installPath: "/x", version: "0.4.0"}]}}' \
  >"$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
_eq "health: the retired fermata plugin, installed → warn with the uninstall" \
    "$("$AGENT" --context - health <<<"$CTX_CC" | jq -c '.checks[] | select(.name == "fermata-plugin") | [.status, .fix]')" \
    '["warn","claude plugins uninstall fermata@maestro"]'
rm "$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
jq -n '{enabledPlugins: {"fermata@maestro": true}}' >"$CLAUDE_CONFIG_DIR/settings.json"
_eq "health: …enabled only → warn" \
    "$("$AGENT" --context - health <<<"$CTX_CC" | jq -r '.checks[] | select(.name == "fermata-plugin") | .status')" warn
jq -n '{enabledPlugins: {"fermata@maestro": false}}' >"$CLAUDE_CONFIG_DIR/settings.json"
_eq "health: …disabled and not installed → nothing said" \
    "$("$AGENT" --context - health <<<"$CTX_CC" | jq -c '[.checks[].name]')" '["claude"]'
unset CLAUDE_CONFIG_DIR
"$AGENT" --context - frobnicate <<<"$CTX_CC" >/dev/null 2>&1; _eq "an unknown verb → exit 1" "$?" 1

# =============================================================================================
echo "install and update (claude stubbed)"

: >"$STUB_LOG"
OUT="$("$AGENT" --context - install <<<"$CTX_CC" 2>&1)"; RC=$?
_eq "install with no maestro marketplace → exit 1" "$RC" 1
_has "…and says how to add it" "$OUT" "claude plugins marketplace add"
_eq "…and installs nothing (maestro-extras is not maestro)" "$(grep -c 'plugins install' "$STUB_LOG")" 0
: >"$STUB_LOG"
OUT="$(STUB_HAS_MAESTRO=1 "$AGENT" --context - install <<<"$CTX_CC" 2>&1)"; RC=$?
_eq "install → exit 0" "$RC" 0
_eq "install runs plugins install baton@maestro" "$(tail -1 "$STUB_LOG")" "plugins install baton@maestro"
: >"$STUB_LOG"
"$AGENT" --context - update <<<"$CTX_CC" >/dev/null 2>&1
_eq "update: the marketplace, then the plugin" "$(tr '\n' '|' <"$STUB_LOG")" \
    "plugins marketplace update maestro|plugins update baton@maestro|"
_eq "claude-code writes no locate pointer" "$(ls "$HOME/.config/baton/root" 2>/dev/null)" ""

# =============================================================================================
echo "freshness (claude-code): the three versions, through the seam"

# A marketplace clone whose origin advertises 2.0.0, and an install record saying what is installed.
PH="$HOME/.claude/plugins"; MSRC="$TMP/mkt-src"; mkdir -p "$MSRC/.claude-plugin" "$MSRC/baton/.claude-plugin" "$PH"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
echo '{"plugins":[{"name":"baton","source":"./baton","version":"2.0.0"}]}' >"$MSRC/.claude-plugin/marketplace.json"
echo '{"version":"2.0.0"}' >"$MSRC/baton/.claude-plugin/plugin.json"
git init -q -b main "$MSRC" && git -C "$MSRC" add -A && git -C "$MSRC" commit -qm init
git clone -q "$MSRC" "$PH/marketplaces/maestro"
_rec() { jq -n --arg v "$1" '{plugins: {"baton@maestro": [{scope: "user", version: $v}]}}' >"$PH/installed_plugins.json"; }
_fr() { "$AGENT" --context - freshness --no-fetch "$@" <<<"$CTX_CC"; }

OUT="$(_fr)"; RC=$?
_eq "nothing installed → not-installed, with the install command" \
    "$RC $(jq -c '[.state, .action, .command, .latest]' <<<"$OUT")" '0 ["not-installed","install","claude plugins install baton@maestro","2.0.0"]'
_rec 1.0.0
_eq "installed behind the channel → update-available" "$(_fr | jq -c '[.state, .installed, .latest]')" '["update-available","1.0.0","2.0.0"]'
_rec 2.0.0
_eq "installed at the channel, running an older copy → restart-needed" \
    "$(_fr --running 1.9.0 | jq -c '[.state, .running]')" '["restart-needed","1.9.0"]'
_eq "all three agree → current" "$(_fr --running 2.0.0 | jq -r .state)" current
_eq "running_drift: none / behind / ahead / unknown" \
    "$(for R in 2.0.0 1.9.0 2.0.1; do _fr --running "$R" | jq -r .running_drift; done | tr '\n' ' ')$(_fr | jq -r .running_drift)" \
    "none behind ahead unknown"
_rec 1.0.0
_eq "running_drift is not hidden behind a worse state" \
    "$(_fr --running 0.9.0 | jq -c '[.state, .running_drift]')" '["update-available","behind"]'
_rec 2.0.0

echo "running-check.sh: the warning identity-writing skills print"
RCK="$HERE/running-check.sh"
_rck() { "$RCK" --context - "$@" <<<"$CTX_CC"; }
for V in 1.9.0 2.0.0 2.1.0; do mkdir -p "$PH/cache/maestro/baton/$V/skills/start"; done
_has "a skill loaded from an older copy → names both versions and the restart" \
    "$(_rck --skill-dir "$PH/cache/maestro/baton/1.9.0/skills/start")" \
    "baton: this session is running baton 1.9.0, but 2.0.0 is installed. Restart the session"
_has "a skill newer than the install record → says the record is stale" \
    "$(_rck --skill-dir "$PH/cache/maestro/baton/2.1.0/skills/start")" "but the install record says 2.0.0"
_eq "the installed copy → silent" "$(_rck --skill-dir "$PH/cache/maestro/baton/2.0.0/skills/start")" ""
_eq "no skill dir (an unsubstituted placeholder) → silent, exit 0" "$(_rck --skill-dir ""; echo "rc=$?")" "rc=0"
_eq "a working clone → silent" "$(_rck --skill-dir "$HERE/../skills/start")" ""
_eq "--format json" "$(_rck --skill-dir "$PH/cache/maestro/baton/1.9.0/skills/start" --format json | jq -c '[.drift, .running, .installed]')" \
    '["behind","1.9.0","2.0.0"]'
_eq "kiro: never drifts (it runs the installed power)" \
    "$("$RCK" --context - --skill-dir "$PH/cache/maestro/baton/1.9.0/skills/start" <<<'{"agent":{"type":"kiro"}}')" ""
"$RCK" --bogus >/dev/null 2>&1; _eq "an unknown argument → exit 1" "$?" 1
_eq "run from a working clone: running is unknown, and it says so" \
    "$(_fr | jq -c '[.running, (.warnings[0] | test("working clone"))]')" '["",true]'
git -C "$PH/marketplaces/maestro" checkout -qb parked
OUT="$(_fr --running 2.0.0)"
_eq "a marketplace parked on a branch: LATEST still from origin" "$(jq -r .latest <<<"$OUT")" 2.0.0
_has "…and it warns" "$(jq -r '.warnings[0]' <<<"$OUT")" "is checked out on 'parked', not 'main'"
_eq "--format env: the names align eval's" \
    "$(_fr --running 2.0.0 --format env | sed 's/=.*//' | tr '\n' ' ')" \
    "export RUNNING_VERSION export INSTALLED_VERSION export LATEST_VERSION export PLUGIN_STATE export PLUGIN_ACTION export PLUGIN_COMMAND export RUNNING_DRIFT export PLUGIN_WARNINGS "
( eval "$(_fr --running 2.0.0 --format env)"; _eq "…and eval gives the values back" "$PLUGIN_STATE|$LATEST_VERSION|$(printf '%s' "$PLUGIN_WARNINGS" | head -c 25)" "current|2.0.0|Marketplace 'maestro' is " )
_fr --format yaml >/dev/null 2>&1; _eq "an unknown --format → exit 1" "$?" 1
rm -rf "$PH"

# =============================================================================================
echo "backend selection"

OUT="$("$AGENT" --context - capabilities <<<'{"agent":{"type":"kiro-x"}}' 2>&1)"; RC=$?
_eq "an unknown agent.type → exit 1" "$RC" 1
_has "…and lists the backends that exist" "$OUT" "implemented backends: claude-code"
for T in '../tracker/beads' 'Claude' '-x' ''; do
  "$AGENT" --type "$T" capabilities >/dev/null 2>&1; RC=$?
  if [ -z "$T" ]; then _eq "an empty --type is the default" "$RC" 0
  else _eq "a malformed type '$T' → exit 1" "$RC" 1; fi
done
_eq "--type beats agent.type" \
    "$("$AGENT" --type claude-code --context - skill-ref x <<<'{"agent":{"type":"kiro-x"}}')" "baton:x"
_eq "a non-object agent block is ignored" \
    "$("$AGENT" --context - skill-ref x <<<'{"agent":"kiro"}')" "baton:x"
"$AGENT" --context "$TMP/none.json" capabilities >/dev/null 2>&1; _eq "an unreadable --context → exit 1" "$?" 1
"$AGENT" --context - capabilities <<<'not json' >/dev/null 2>&1; _eq "a non-JSON --context → exit 1" "$?" 1
"$AGENT" --context - capabilities <<<'[1]' >/dev/null 2>&1; _eq "a non-object --context → exit 1" "$?" 1
"$AGENT" >/dev/null 2>&1; _eq "no verb → exit 1" "$?" 1

# =============================================================================================
echo "the dispatcher, against a fake backend"

mkdir -p "$TMP/fake/scripts/agent"
cp "$AGENT" "$TMP/fake/scripts/agent.sh"
cat >"$TMP/fake/scripts/agent/fake.sh" <<'FAKE'
#!/usr/bin/env bash
case "$1" in
  env)         jq -cn '{type: env.BATON_AGENT_TYPE, config: (env.BATON_AGENT_CONFIG | fromjson), root: env.BATON_ROOT}' ;;
  launch-argv) shift; printf '%s\n' "$*" >"$FAKE_ARGS"; printf '%s\n' "$FAKE_OUT" ;;
  resume-argv) exit 4 ;;
  freshness)   printf '%s\n' "$FAKE_OUT" ;;
esac
FAKE
FA="$TMP/fake/scripts/agent.sh"; export FAKE_ARGS="$TMP/fake.args"
CTX_FAKE='{"agent":{"type":"fake","fake":{"agent":"dev"}}}'

_eq "BATON_AGENT_TYPE, BATON_AGENT_CONFIG and BATON_ROOT reach the backend" \
    "$("$FA" --context - env <<<"$CTX_FAKE")" \
    "$(jq -cn --arg r "$TMP/fake" '{type:"fake",config:{type:"fake",fake:{agent:"dev"}},root:$r}')"
FAKE_OUT='{"argv":["a"],"args":[]}' "$FA" --context - launch-argv --role worker --dir /w --format sh --unattended <<<"$CTX_FAKE" >/dev/null
_eq "--dir and --format are not passed to the backend" "$(cat "$FAKE_ARGS")" "--role worker --unattended"
for BADOUT in '["a"]' '{"argv":[],"args":[]}' '{"argv":["a",""],"args":[]}' '{"argv":["a"]}' \
              '{"argv":["a"],"args":["--x y"]}' '{"argv":["a"],"args":[""]}' '{"argv":[1],"args":[]}' 'nope' ''; do
  OUT="$(FAKE_OUT="$BADOUT" "$FA" --context - launch-argv --role worker <<<"$CTX_FAKE" 2>/dev/null)"; RC=$?
  _eq "a malformed launch object is refused: $BADOUT" "$RC/$OUT" "1/"
done
"$FA" --context - resume-argv x <<<"$CTX_FAKE" >/dev/null 2>&1; _eq "a backend's exit 4 reaches the caller" "$?" 4
GOOD='{"running":"","installed":"1","latest":"1","state":"current","action":"none","command":"","running_drift":"unknown","warnings":[]}'
for BADOUT in "$(jq -c '.state = "fine"' <<<"$GOOD")" "$(jq -c '.action = "panic"' <<<"$GOOD")" \
              "$(jq -c '.running_drift = "sideways"' <<<"$GOOD")" "$(jq -c 'del(.running_drift)' <<<"$GOOD")" \
              "$(jq -c 'del(.latest)' <<<"$GOOD")" "$(jq -c '.warnings = "x"' <<<"$GOOD")" 'nope' ''; do
  OUT="$(FAKE_OUT="$BADOUT" "$FA" --context - freshness <<<"$CTX_FAKE" 2>/dev/null)"; RC=$?
  _eq "a malformed freshness object is refused: $BADOUT" "$RC/$OUT" "1/"
done
QUOTED="$(jq -c '.command = "say '"'"'hi'"'"' && x=$(y)" | .warnings = ["a b", "c'"'"'d"]' <<<"$GOOD")"
( eval "$(FAKE_OUT="$QUOTED" "$FA" --context - freshness --format env <<<"$CTX_FAKE")"
  _eq "--format env survives quotes, \$( and newlines" "$PLUGIN_COMMAND|$PLUGIN_WARNINGS" "say 'hi' && x=\$(y)|a b
c'd" )

# =============================================================================================
echo "the schema lists exactly the backends that exist"

_eq "agent.type enum == scripts/agent/*.sh" \
    "$(jq -r '.properties.agent.properties.type.enum[]' "$SCHEMA" | sort | tr '\n' ' ')" \
    "$(cd "$HERE/agent" && ls -1 *.sh | sed 's/\.sh$//' | sort | tr '\n' ' ')"

# =============================================================================================
if command -v zsh >/dev/null 2>&1; then
  echo "shell/baton.zsh: the home command comes from the seam"
  WS="$TMP/ws"; mkdir -p "$WS"
  _home() { # $1 = dangerous, $2 = resolver
    BATON_RESOLVER="$2" zsh -c 'source "$1"; _baton_home_cmd "$2" one "$3"' _ "$ROOT/shell/baton.zsh" "$1" "$WS" 2>/dev/null
  }
  _eq "unattended" "$(_home 1 "$HERE/resolve-context.sh")" \
      "$RUN launch --agent claude-code --dir $WS -- env BATON_SESSION_DIR=$WS claude --dangerously-skip-permissions 'run baton:session-start'"
  _eq "attended" "$(_home 0 "$HERE/resolve-context.sh")" \
      "$RUN launch --agent claude-code --dir $WS -- env BATON_SESSION_DIR=$WS claude 'run baton:session-start'"
  # A baton too old to have agent.sh: the command it always ran.
  mkdir -p "$TMP/old/scripts"; cp "$HERE/resolve-context.sh" "$TMP/old/scripts/"
  _eq "no agent.sh → the pre-seam command" "$(_home 1 "$TMP/old/scripts/resolve-context.sh")" \
      'claude --dangerously-skip-permissions "run baton:session-start"'
  mkdir -p "$HOME/.config/baton" "$TMP/ptr/baton/scripts"; printf '%s\n' "$TMP/ptr/baton" >"$HOME/.config/baton/root"
  cp "$HERE/resolve-context.sh" "$TMP/ptr/baton/scripts/"
  _eq "the resolver comes from the locate pointer" \
      "$(zsh -c 'source "$1"; _baton_resolver' _ "$ROOT/shell/baton.zsh" 2>/dev/null)" "$TMP/ptr/baton/scripts/resolve-context.sh"
  rm -rf "$HOME/.config"
fi

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
