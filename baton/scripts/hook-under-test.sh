# shellcheck shell=bash
# baton — sourced by the hook tests so each runs against baton-hook as every agent it serves:
#
#   HOOK_IMPL=claude-code  baton-hook through hooks/run, decoding Claude Code payloads (the default)
#   HOOK_IMPL=kiro         baton-hook through hooks/run, decoding kiro payloads
#
# The binary is $BATON_HOOK_BIN, else built with cargo from this checkout; test-baton-hook.sh builds
# it once and runs every test as both agents.
# Defines: _hook <session-start|primary|foreign>, _payload <command> <cwd>, _context and
# _session_env (exports the session's launch directory as this agent sees it).

HOOK_IMPL="${HOOK_IMPL:-claude-code}"
_HOOKS="$(cd "$(dirname "${BASH_SOURCE[0]}")/../hooks" && pwd)"
unset BATON_SESSION_DIR
case "$HOOK_IMPL" in
  claude-code|kiro) ;;
  *) echo "HOOK_IMPL must be claude-code or kiro" >&2; exit 2 ;;
esac
if [ -z "${BATON_HOOK_BIN:-}" ]; then
  cargo build -q --manifest-path "$_HOOKS/../../Cargo.toml" -p baton-hook \
    || { echo "cargo build failed (set BATON_HOOK_BIN to use a built binary)" >&2; exit 2; }
  BATON_HOOK_BIN="$_HOOKS/../../target/debug/baton-hook"
fi
[ -x "$BATON_HOOK_BIN" ] || { echo "not executable: $BATON_HOOK_BIN" >&2; exit 2; }
export BATON_HOOK_BIN
echo "(hook implementation: baton-hook as $HOOK_IMPL)"

# Run one hook with stdin passed through. The binary runs both guards for any shell call; each
# test's commands only concern the guard under test.
_hook() {
  case "$1" in
    session-start) "$_HOOKS/run" "$HOOK_IMPL" session-start ;;
    *) "$_HOOKS/run" "$HOOK_IMPL" pre-tool ;;
  esac
}

# _session_env <baton session dir> <claude project dir>: export the launch directory. kiro has no
# project dir of its own, so there baton's launch sets BATON_SESSION_DIR to it.
_session_env() {
  if [ "$HOOK_IMPL" = kiro ]; then
    export BATON_SESSION_DIR="${1:-$2}"; unset CLAUDE_PROJECT_DIR
  else export BATON_SESSION_DIR="$1" CLAUDE_PROJECT_DIR="$2"; fi
}

# A PreToolUse payload for a shell command, in this agent's shape.
_payload() {
  local tool=Bash; [ "$HOOK_IMPL" = kiro ] && tool=execute_bash
  jq -cn --arg t "$tool" --arg c "$1" --arg d "$2" \
    '{hook_event_name:"PreToolUse",tool_name:$t,cwd:$d,tool_input:{command:$c}}'
}

# The text a session-start output hands the model, from stdin; non-zero when it is not well formed.
_context() {
  local out; out="$(cat)"
  if [ "$HOOK_IMPL" = kiro ]; then [ -n "$out" ] && printf '%s\n' "$out"; return; fi
  jq -er 'select(.hookSpecificOutput.hookEventName == "SessionStart")
          | .hookSpecificOutput.additionalContext' <<<"$out" 2>/dev/null
}
