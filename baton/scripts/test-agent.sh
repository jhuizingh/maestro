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

CTX_NONE='{"name":"one","task_tracking":{"dir":"/x"}}'
CTX_CC='{"name":"one","task_tracking":{"dir":"/x"},"agent":{"type":"claude-code","claude-code":{"k":1}}}'

# A command line printed by --format sh, re-split by a real shell, one word per line.
_resplit() { bash -c 'eval "set -- $1"; printf "%s\n" "$@"' _ "$1"; }

# =============================================================================================
echo "launch-argv: claude-code, unchanged from before the seam"

_eq "worker, unattended" \
    "$("$AGENT" --context - launch-argv --role worker --unattended <<<"$CTX_NONE")" \
    '{"argv":["claude","--dangerously-skip-permissions"],"args":["--dangerously-skip-permissions"]}'
_eq "worker, attended: no flags and no prompt" \
    "$("$AGENT" --context - launch-argv --role worker <<<"$CTX_CC")" '{"argv":["claude"],"args":[]}'
_eq "home: the session-start prompt, never in args" \
    "$("$AGENT" --context - launch-argv --role home --unattended <<<"$CTX_CC")" \
    '{"argv":["claude","--dangerously-skip-permissions","run baton:session-start"],"args":["--dangerously-skip-permissions"]}'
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
_eq "--dir puts env BATON_SESSION_DIR in front of argv, not in args" \
    "$("$AGENT" --context - launch-argv --role worker --dir "$D" --unattended <<<"$CTX_CC")" \
    "$(jq -cn --arg d "$D" '{argv:["env","BATON_SESSION_DIR="+$d,"claude","--dangerously-skip-permissions"],args:["--dangerously-skip-permissions"]}')"
"$AGENT" --context - launch-argv --role worker --dir rel/path <<<"$CTX_CC" >/dev/null 2>&1
_eq "a relative --dir → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role worker --dir "" <<<"$CTX_CC" >/dev/null 2>&1
_eq "an empty --dir → exit 1" "$?" 1
"$AGENT" --context - launch-argv --role worker --format yaml <<<"$CTX_CC" >/dev/null 2>&1
_eq "an unknown --format → exit 1" "$?" 1

_eq "--format sh quotes only what needs it" \
    "$("$AGENT" --context - launch-argv --role home --dir /w/x --unattended --format sh <<<"$CTX_CC")" \
    "env BATON_SESSION_DIR=/w/x claude --dangerously-skip-permissions 'run baton:session-start'"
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

_eq "an id" "$("$AGENT" --context - resume-argv 0f1e-2d <<<"$CTX_CC")" '{"argv":["claude","--resume","0f1e-2d"],"args":[]}'
_eq "with --dir" "$("$AGENT" --context - resume-argv 0f1e --dir /w <<<"$CTX_CC" | jq -c .argv)" \
    '["env","BATON_SESSION_DIR=/w","claude","--resume","0f1e"]'
"$AGENT" --context - resume-argv <<<"$CTX_CC" >/dev/null 2>&1; _eq "no id → exit 1" "$?" 1
"$AGENT" --context - resume-argv --resume <<<"$CTX_CC" >/dev/null 2>&1; _eq "a flag for an id → exit 1" "$?" 1

# =============================================================================================
echo "capabilities, skill-ref, planned verbs"

CAPS="$("$AGENT" --context - capabilities <<<"$CTX_CC")"
_eq "capabilities" "$(jq -c '[.background_agents, .scheduler, .hook_context_format, .shell_tool_names, .modal_ask_tools]' <<<"$CAPS")" \
    '[true,true,"json",["Bash"],["AskUserQuestion"]]'
_eq "skill-ref" "$("$AGENT" --context - skill-ref finish <<<"$CTX_CC")" "baton:finish"
"$AGENT" --context - skill-ref 'x; rm' <<<"$CTX_CC" >/dev/null 2>&1; _eq "skill-ref refuses a non-name" "$?" 1
"$AGENT" --context - freshness <<<"$CTX_CC" >/dev/null 2>&1; _eq "freshness is not on the seam yet → exit 4" "$?" 4
_eq "sessions: claude agents --json, normalised" "$("$AGENT" --context - sessions <<<"$CTX_CC")" \
    '[{"id":"s1","name":"n","cwd":"/w","status":"working","waiting_for":null}]'
_eq "health: the claude binary" "$("$AGENT" --context - health <<<"$CTX_CC" | jq -c '[.checks[] | [.name, .status]]')" \
    '[["claude","ok"]]'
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
      "env BATON_SESSION_DIR=$WS claude --dangerously-skip-permissions 'run baton:session-start'"
  _eq "attended" "$(_home 0 "$HERE/resolve-context.sh")" "env BATON_SESSION_DIR=$WS claude 'run baton:session-start'"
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
