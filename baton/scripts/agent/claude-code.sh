#!/usr/bin/env bash
# baton — agent backend: Claude Code. Called by scripts/agent.sh, never directly; the contract is
# references/agent.md.
#
# Requires: jq; claude for install and update only.

set -uo pipefail

_die() { echo "agent(claude-code): $*" >&2; exit 1; }

VERB="${1:-}"; [ $# -gt 0 ] && shift

case "$VERB" in
  launch-argv)
    ROLE=""; PROMPT=""; HAVE_PROMPT=""; UNATTENDED=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --role)       [ $# -ge 2 ] || _die "--role needs a value"; ROLE="$2"; shift 2 ;;
        --prompt)     [ $# -ge 2 ] || _die "--prompt needs a value"; PROMPT="$2"; HAVE_PROMPT=1; shift 2 ;;
        --unattended) UNATTENDED=1; shift ;;
        *) _die "launch-argv: unknown argument '$1'" ;;
      esac
    done
    case "$ROLE" in
      # A worker gets no prompt: the SessionStart hook tells it to run baton:resume.
      home)   [ -n "$HAVE_PROMPT" ] || PROMPT="run baton:session-start" ;;
      worker) ;;
      *) _die "launch-argv: --role must be home or worker" ;;
    esac
    jq -cn --arg p "$PROMPT" --arg u "$UNATTENDED" '
      (if $u == "" then [] else ["--dangerously-skip-permissions"] end) as $args
      | {argv: (["claude"] + $args + (if $p == "" then [] else [$p] end)), args: $args}'
    ;;

  resume-argv)
    [ $# -eq 1 ] && [ -n "$1" ] || _die "usage: resume-argv <session-id>"
    case "$1" in -*) _die "resume-argv: '$1' is not a session id" ;; esac
    jq -cn --arg id "$1" '{argv: ["claude", "--resume", $id], args: []}'
    ;;

  install)
    command -v claude >/dev/null 2>&1 || _die "claude is not on PATH"
    claude plugins marketplace list 2>/dev/null | grep -qE '(^|[^[:alnum:]_-])maestro([^[:alnum:]_-]|$)' \
      || _die "the maestro marketplace is not configured; add it first: claude plugins marketplace add <owner>/maestro"
    claude plugins install baton@maestro 2>&1
    ;;

  update)
    command -v claude >/dev/null 2>&1 || _die "claude is not on PATH"
    claude plugins marketplace update maestro 2>&1 || _die "marketplace update failed"
    claude plugins update baton@maestro 2>&1
    ;;

  capabilities)
    jq -cn '{background_agents: true, scheduler: true, hook_context_format: "json",
             shell_tool_names: ["Bash"], modal_ask_tools: ["AskUserQuestion"],
             transcripts: "claude-code-jsonl"}'
    ;;

  skill-ref)
    [ $# -eq 1 ] && [[ "$1" =~ ^[a-z0-9][a-z0-9-]*$ ]] || _die "usage: skill-ref <skill-name>"
    printf 'baton:%s\n' "$1"
    ;;

  sessions)
    [ $# -eq 0 ] || _die "sessions takes no arguments"
    BATON_SESSIONS_TYPE="${BATON_SESSIONS_TYPE:-claude-code}" exec "$BATON_ROOT/scripts/sessions.sh" list
    ;;

  health)
    [ $# -eq 0 ] || _die "health takes no arguments"
    if command -v claude >/dev/null 2>&1; then
      jq -cn --arg d "$(claude --version 2>/dev/null | head -1) → $(command -v claude)" \
        '{checks: [{name: "claude", status: "ok", detail: $d}]}'
    else
      jq -cn '{checks: [{name: "claude", status: "fail", detail: "not installed",
                         fix: "https://docs.claude.com/en/docs/claude-code/setup"}]}'
    fi
    ;;

  freshness)
    # The three-version report (RUNNING/INSTALLED/LATEST) for baton@maestro. Its header says
    # where each value may and may not be read from; --no-fetch, --plugin and --running pass on.
    exec bash "$BATON_ROOT/scripts/freshness/claude-code.sh" "$@" --format json
    ;;

  "") _die "no verb given" ;;
  *) _die "unknown verb '$VERB'" ;;
esac
