# shellcheck shell=bash
# baton — sourced by the hook tests so each runs against every implementation of a hook:
#
#   HOOK_IMPL=shell        the shell hooks in hooks/ (the default)
#   HOOK_IMPL=claude-code  baton-hook through hooks/run, decoding Claude Code payloads
#   HOOK_IMPL=kiro         baton-hook through hooks/run, decoding kiro payloads
#
# The binary is $BATON_HOOK_BIN; test-hook-parity.sh builds it and runs every test under all three.
# Defines: _hook <session-start|primary|foreign>, _payload <command> <cwd>, _context, _session_env
# (exports the session's launch directory as this agent sees it), and _parity, which checks the
# binary's output against the shell hook's for the same call.

HOOK_IMPL="${HOOK_IMPL:-shell}"
_HOOKS="$(cd "$(dirname "${BASH_SOURCE[0]}")/../hooks" && pwd)"
unset BATON_SESSION_DIR
case "$HOOK_IMPL" in
  shell|claude-code|kiro) ;;
  *) echo "HOOK_IMPL must be shell, claude-code or kiro" >&2; exit 2 ;;
esac
if [ "$HOOK_IMPL" != shell ]; then
  [ -x "${BATON_HOOK_BIN:-}" ] || { echo "HOOK_IMPL=$HOOK_IMPL needs BATON_HOOK_BIN" >&2; exit 2; }
  export BATON_HOOK_BIN
fi
echo "(hook implementation: $HOOK_IMPL)"

# Run one hook with stdin passed through. The binary runs both guards for any shell call; each
# test's commands only concern the guard under test. `_IMPL` overrides HOOK_IMPL for one call.
_hook() {
  case "${_IMPL:-$HOOK_IMPL}:$1" in
    shell:session-start) "$_HOOKS/session-start-detect.sh" ;;
    shell:primary) "$_HOOKS/guard-primary-clone.sh" ;;
    shell:foreign) "$_HOOKS/guard-foreign-worktree.sh" ;;
    *:session-start) "$_HOOKS/run" "${_IMPL:-$HOOK_IMPL}" session-start ;;
    *) "$_HOOKS/run" "${_IMPL:-$HOOK_IMPL}" pre-tool ;;
  esac
}

# _session_env <baton session dir> <claude project dir>: export the launch directory. kiro has no
# project dir of its own, so there baton's launch sets BATON_SESSION_DIR to it. `_IMPL` overrides.
_session_env() {
  if [ "${_IMPL:-$HOOK_IMPL}" = kiro ]; then
    export BATON_SESSION_DIR="${1:-$2}"; unset CLAUDE_PROJECT_DIR
  else export BATON_SESSION_DIR="$1" CLAUDE_PROJECT_DIR="$2"; fi
}

# A PreToolUse payload for a shell command, in this agent's shape.
_payload() {
  local tool=Bash; [ "${_IMPL:-$HOOK_IMPL}" = kiro ] && tool=execute_bash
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

# _parity <guard> <command> <cwd> <baton session dir> <project dir> <rc> <output>: empty when the
# shell guard, given the same call, exits with the same status and says exactly the same; otherwise
# what it said instead.
# Always empty under HOOK_IMPL=shell.
_parity() {
  [ "$HOOK_IMPL" = shell ] && return 0
  local out rc
  local sdir="$4"; [ "$HOOK_IMPL" = kiro ] && sdir="${4:-$5}"
  out="$(_IMPL=shell; _session_env "$sdir" "$5"; _payload "$2" "$3" | _hook "$1" 2>&1)"; rc=$?
  [ "$rc" = "$6" ] && [ "$out" = "$7" ] || printf 'the shell hook gave rc %s: %s' "$rc" "$out"
}
