#!/usr/bin/env bash
# baton — no skill, script or hook runs an agent's CLI directly. Only the agent seam does.
#
# The rule (CLAUDE.md, "Interface first"): `claude` and `kiro-cli` are run by their own backend,
# reached through scripts/agent.sh, and by nothing else. A caller that runs `claude` itself works
# on Claude Code and silently does nothing (or fails) on kiro. That is the tracker's `bd` story
# again, where the count of direct callers grew to fourteen skills before the seam existed.
#
# Allowed to run an agent's binary, and only its own:
#   scripts/agent/<type>.sh, scripts/sessions/<type>.sh, scripts/freshness/<type>.sh
# where <type> is claude-code for `claude` and kiro for `kiro-cli`.
#
# Scanned: every shell file under baton/ (scripts, hooks, shell/), whole, minus comments; and the
# fenced bash/sh/zsh blocks of the Markdown an agent executes (skills/, references/). Prose may name
# the commands freely, and README.md's install steps are for a person; only code is checked.
# fermata's Rust source is checked too (since 4e, when it began relaunching through
# `agent.sh resume-argv`): no `run_cmd` or `Command::new` of either binary. Tests (test-*) are
# exempt: they stub the binaries.
#
# A line that must run one anyway (the pre-seam fallback in shell/baton.zsh, for a baton too old
# to have agent.sh) carries `agent-seam: allow` and a reason in a comment on the same line.
#
# Exit 0 = no direct calls.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(dirname "$HERE")"
SELF_TEST=""; [ "${1:-}" = --self-test ] && SELF_TEST=1

# A command word: at the start of a line, after a shell separator, or opening a quoted string (a
# command built as a string to run later, as for tmux), followed by space or end.
CMD_RE='(^|[;&|({!`"'"'"']|\$\(|[[:space:]])(claude|kiro-cli)([[:space:]]|$|[;)|&`"'"'"'])'

_owner() { case "$1" in claude) echo claude-code ;; kiro-cli) echo kiro ;; esac; }

# _scan <file> <lines...on stdin as "lineno<TAB>text">: print offending "file:line: text".
_scan() {
  local f="$1" rel base dir n text code bin
  rel="${f#"$ROOT"/}"; base="$(basename "$f" .sh)"; dir="$(basename "$(dirname "$f")")"
  while IFS=$'\t' read -r n text; do
    case "$text" in *agent-seam:\ allow*) continue ;; esac
    code="$(sed -E 's/^[[:space:]]*#.*$//; s/[[:space:]]#[^"'"'"']*$//' <<<"$text")"
    [[ "$code" =~ $CMD_RE ]] || continue
    bin="${BASH_REMATCH[2]}"
    case "$dir" in agent|sessions|freshness)
      [ "$base" = "$(_owner "$bin")" ] && [ "$(basename "$(dirname "$(dirname "$f")")")" = scripts ] && continue ;;
    esac
    printf '%s:%s: %s\n' "$rel" "$n" "$(sed -E 's/^[[:space:]]+//' <<<"$text")"
  done
}

_shell_files() {
  find "$ROOT/scripts" "$ROOT/hooks" "$ROOT/shell" -type f \
       \( -name '*.sh' -o -name '*.zsh' -o -name run \) ! -name 'test-*' 2>/dev/null | sort
}

# What an agent executes: skills and the references they send it to. README.md is excluded on
# purpose: its install steps are commands for a person to type.
_md_files() { find "$ROOT/skills" "$ROOT/references" -type f -name '*.md' 2>/dev/null | sort; }

# Lines of a shell file, numbered.
_lines() { awk '{printf "%d\t%s\n", NR, $0}' "$1"; }

# Lines inside ```bash / ```sh / ```zsh / ```shell fences of a Markdown file, numbered.
_fenced() {
  awk '
    /^[[:space:]]*```/ {
      if (fence) { fence = 0; next }
      if ($0 ~ /^[[:space:]]*```(bash|sh|zsh|shell)[[:space:]]*$/) fence = 1
      next
    }
    fence { printf "%d\t%s\n", NR, $0 }' "$1"
}

_all() {
  local f
  while IFS= read -r f; do _lines "$f" | _scan "$f"; done < <(_shell_files)
  while IFS= read -r f; do _fenced "$f" | _scan "$f"; done < <(_md_files)
}

if [ -n "$SELF_TEST" ]; then
  # The detector itself: what counts as a call and what does not.
  PASS=0; FAIL=0
  _t() { # $1 want(hit|ok) $2 path-under-root $3 line
    local got; got="$(printf '1\t%s\n' "$3" | _scan "$ROOT/$2")"
    if { [ "$1" = hit ] && [ -n "$got" ]; } || { [ "$1" = ok ] && [ -z "$got" ]; }; then
      PASS=$((PASS+1)); printf '  ✅ %s  %s: %s\n' "$1" "$2" "$3"
    else FAIL=$((FAIL+1)); printf '  ❌ want %s  %s: %s\n' "$1" "$2" "$3"; fi
  }
  _t hit scripts/x.sh 'claude plugins update baton@maestro'
  _t hit scripts/x.sh 'OUT="$(claude agents --json)"'
  _t hit scripts/x.sh 'command -v claude >/dev/null && echo y'
  _t hit scripts/x.sh '  kiro-cli chat --v3'
  _t hit scripts/x.sh 'x && claude'
  _t hit skills/x/SKILL.md 'claude --resume "$ID"'
  _t hit shell/x.zsh "print -r -- 'claude --dangerously-skip-permissions'"
  _t ok  scripts/x.sh '# claude plugins update is what this replaces'
  _t ok  scripts/x.sh 'echo hi   # then claude runs'
  _t ok  scripts/x.sh 'BATON_SESSIONS_TYPE=claude-code'
  _t ok  scripts/x.sh 'P="$HOME/.claude/plugins"'
  _t ok  scripts/x.sh 'jq -r .claude_args'
  _t ok  scripts/x.sh 'print -r -- "claude x"   # agent-seam: allow (pre-seam fallback)'
  _t ok  scripts/agent/claude-code.sh 'claude plugins update baton@maestro'
  _t ok  scripts/sessions/claude-code.sh 'claude agents --json'
  _t ok  scripts/freshness/claude-code.sh 'claude plugins list --json'
  _t ok  scripts/agent/kiro.sh 'kiro-cli powers install "$d"'
  _t hit scripts/agent/kiro.sh 'claude --version'
  _t hit scripts/agent/claude-code.sh 'kiro-cli whoami'
  _t hit scripts/other/claude-code.sh 'claude --version'
  echo; echo "$PASS passed, $FAIL failed"; [ "$FAIL" -eq 0 ]; exit
fi

# Fail closed: a detector that silently reads nothing passes everything.
[ -n "$(_fenced "$ROOT/skills/session-start/SKILL.md")" ] \
  || { echo "test-agent-calls: extracted no fenced code from skills/session-start/SKILL.md" >&2; exit 2; }
[ -n "$(_shell_files)" ] || { echo "test-agent-calls: found no shell files" >&2; exit 2; }

# fermata: a Rust call that runs an agent's binary as a program.
RS='(run_cmd|Command::new)\([[:space:]]*"(claude|kiro-cli)"'
[ "$(printf '%s\n' 'run_cmd("claude", &a)' 'Command::new("kiro-cli")' '"claude-code"' | grep -cE "$RS")" = 2 ] \
  || { echo "test-agent-calls: the Rust pattern is broken" >&2; exit 2; }

OUT="$(_all)"
if [ -d "$ROOT/../fermata/src" ]; then
  RH="$(grep -rnE "$RS" "$ROOT/../fermata/src" --include='*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' || true)"
  [ -z "$RH" ] || OUT="${OUT:+$OUT
}$(sed "s|^$ROOT/../||" <<<"$RH")"
fi
if [ -n "$OUT" ]; then
  echo "Direct agent CLI calls outside the agent seam (use scripts/agent.sh; references/agent.md):"
  printf '%s\n' "$OUT"
  exit 1
fi
echo "no direct agent CLI calls outside the agent seam"
