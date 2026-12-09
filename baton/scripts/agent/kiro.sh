#!/usr/bin/env bash
# baton — agent backend: kiro-cli. Called by scripts/agent.sh, never directly; the contract is
# references/agent.md, and what kiro does and doesn't offer is docs/kiro-agent-plan.md (§3 and
# Appendix A).
#
# What an install puts where (all of it rebuilt from $BATON_ROOT on every install, so `install`
# and `update` are idempotent):
#
#   a power named `baton`      skills renamed baton:<x> → baton-<x>, plus references/ and README.md
#                              so the skills' relative links resolve. Built in
#                              ${XDG_DATA_HOME:-~/.local/share}/baton/kiro-power/baton, then
#                              `kiro-cli powers install`, which copies it to
#                              $KIRO_HOME/powers/installed/baton.
#   $KIRO_HOME/hooks/baton.json  baton's hooks (a power cannot carry hooks): SessionStart and
#                              UserPromptSubmit → `hooks/run kiro session-start`, PreToolUse on
#                              execute_bash → `hooks/run kiro pre-tool`, and the session events
#                              → `hooks/run kiro event` (references/state.md).
#   the locate pointer         ${XDG_CONFIG_HOME:-~/.config}/baton/root → $BATON_ROOT, since kiro
#                              leaves no install record a skill could read.
#
# $BATON_ROOT must be a baton inside a plain git clone of maestro (not a linked worktree, not a
# plugin cache): the pointer and the hooks file name it, so it has to outlive this command, and
# `update` is `git pull` there plus a reinstall.
#
# $KIRO_HOME relocates ~/.kiro, as it does for kiro-cli itself.
#
# Requires: jq, perl; kiro-cli for install, update and health; git for install and update.

set -uo pipefail

_die() { echo "agent(kiro): $*" >&2; exit 1; }

KH="${KIRO_HOME:-$HOME/.kiro}"
POINTER="${XDG_CONFIG_HOME:-$HOME/.config}/baton/root"
STAGE="${XDG_DATA_HOME:-$HOME/.local/share}/baton/kiro-power/baton"
HOOKS_FILE="$KH/hooks/baton.json"
POWER_DIR="$KH/powers/installed/baton"
POWER_SCHEMA="https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"
TRUST_KEY="chat.disableTrustAllConfirmation"

# Backend-owned settings (agent.kiro.*), from the context's agent block.
_cfg() {
  local c="${BATON_AGENT_CONFIG:-}"; [ -n "$c" ] || c='{}'
  jq -r --arg k "$1" '.kiro[$k] // empty | strings' <<<"$c" 2>/dev/null
}

_root() { (cd -P "${BATON_ROOT:?BATON_ROOT is not set}" 2>/dev/null && pwd) || _die "BATON_ROOT '$BATON_ROOT' is not a directory"; }

_version() { jq -r '.version // empty' "$1/.claude-plugin/plugin.json" 2>/dev/null; }

_skills() { (cd "$1/skills" && for d in */; do [ -f "$d/SKILL.md" ] && printf '%s\n' "${d%/}"; done); }

# The hooks file, exactly as install writes it. health compares against this.
# The `event` hooks write the session's record to the state directory (references/state.md).
# PostToolUse is left out: baton reads it only for dialog tools, and kiro has none. Neither is
# PermissionRequest registered: kiro fires it under --trust-all-tools too, so it would mark every
# unattended session as waiting on the person.
_hooks_json() {
  local run; run="$(printf '%q' "$1/hooks/run")"
  jq -n --arg ss "$run kiro session-start" --arg pt "$run kiro pre-tool" --arg ev "$run kiro event" '{
    version: "v1",
    hooks: ([
      {name: "baton-session-start", trigger: "SessionStart",
       action: {type: "command", command: $ss}},
      {name: "baton-session-start-on-prompt", trigger: "UserPromptSubmit",
       action: {type: "command", command: $ss}},
      {name: "baton-guards", trigger: "PreToolUse", matcher: "execute_bash",
       action: {type: "command", command: $pt}}
    ] + [ "UserPromptSubmit", "SessionStart", "PreToolUse", "Stop", "SessionEnd"
          | {name: ("baton-event-" + .), trigger: ., action: {type: "command", command: $ev}} ])}'
}

# Is $1 inside a git checkout that is not a linked worktree? Prints the checkout's top level.
_clone_top() {
  local top gd cd
  top="$(git -C "$1" rev-parse --show-toplevel 2>/dev/null)" || return 1
  gd="$(cd "$1" && cd -P "$(git rev-parse --git-dir)" && pwd)"
  cd="$(cd "$1" && cd -P "$(git rev-parse --git-common-dir)" && pwd)"
  [ "$gd" = "$cd" ] || return 2
  printf '%s\n' "$top"
}

_require_clone() {
  local rc top
  top="$(_clone_top "$1")"; rc=$?
  case "$rc" in
    0) printf '%s\n' "$top" ;;
    2) _die "$1 is in a linked git worktree, which baton:cleanup-worktrees deletes; install from the primary clone of maestro instead" ;;
    *) _die "$1 is not in a git clone of maestro; clone it (git clone <owner>/maestro) and run <clone>/baton/scripts/agent.sh --type kiro install" ;;
  esac
}

# Write $2 to $1 only when it differs; say which.
_put() {
  local f="$1" body="$2" what="$3"
  if [ -f "$f" ] && [ "$(cat "$f")" = "$body" ]; then echo "  $what: unchanged ($f)"; return 0; fi
  mkdir -p "$(dirname "$f")" || _die "cannot create $(dirname "$f")"
  printf '%s\n' "$body" >"$f.tmp.$$" && mv "$f.tmp.$$" "$f" || { rm -f "$f.tmp.$$"; _die "cannot write $f"; }
  echo "  $what: written ($f)"
}

# The skills under $1 whose frontmatter description is over 1024 characters, one per line with its
# length. kiro drops such a skill from its catalogue without a word (the Agent Skills limit), so
# the install refuses one rather than ship a power missing it.
_long_descriptions() {
  local s
  while IFS= read -r s; do
    perl -CSD -ne 'if ($.>1 && /^---$/) { exit } if (/^description:\s*(.*)$/) {
        my $d = $1; $d =~ s/^"(.*)"$/$1/; print length($d), "\n"; exit }' "$1/skills/$s/SKILL.md" \
      | awk -v s="$s" '$1 > 1024 { print s " (" $1 ")" }'
  done < <(_skills "$1")
}

# Build the power from $1 (a baton directory) into $STAGE.
_build_power() {
  local src="$1" names alt s long
  names="$(_skills "$src")"; [ -n "$names" ] || _die "no skills found under $src/skills"
  long="$(_long_descriptions "$src")"
  [ -z "$long" ] || _die "kiro drops a skill whose description is over 1024 characters; shorten: $(paste -sd, - <<<"$long" | sed 's/,/, /g')"
  alt="$(tr '\n' '|' <<<"$names" | sed 's/|$//')"
  rm -rf "$STAGE" && mkdir -p "$STAGE/skills" || _die "cannot create $STAGE"
  jq -n --arg schema "$POWER_SCHEMA" --arg v "$(_version "$src")" \
        --slurpfile p "$src/.claude-plugin/plugin.json" '{
    "$schema": $schema, name: "baton", displayName: "baton", version: $v,
    description: ($p[0].description // "baton"), keywords: ($p[0].keywords // [])}' \
    >"$STAGE/plugin.json" || _die "cannot write the power manifest"
  while IFS= read -r s; do
    cp -R "$src/skills/$s" "$STAGE/skills/baton-$s" || _die "cannot copy skill $s"
    # kiro wants `name` equal to the folder name; Claude Code takes the folder name implicitly.
    perl -0pi -e 's/\A---\n(?:name:[^\n]*\n)?/---\nname: baton-'"$s"'\n/' "$STAGE/skills/baton-$s/SKILL.md"
  done <<<"$names"
  [ -d "$src/references" ] && cp -R "$src/references" "$STAGE/references"
  [ -f "$src/README.md" ] && cp "$src/README.md" "$STAGE/README.md"
  # kiro has no plugin:skill namespace: every baton:<skill> becomes baton-<skill>.
  find "$STAGE" -type f ! -path "$STAGE/plugin.json" -print0 \
    | xargs -0 perl -pi -e 's/\bbaton:('"$alt"')(?![a-z0-9-])/baton-$1/g' \
    || _die "cannot rename the skill references"
}

_trust_all_accepted() {
  [ "$(jq -r --arg k "$TRUST_KEY" '.[$k] // false' "$KH/settings/cli.json" 2>/dev/null)" = true ]
}

_install() {
  local root
  command -v kiro-cli >/dev/null 2>&1 || _die "kiro-cli is not on PATH (macOS: brew install --cask kiro-cli)"
  root="$(_root)"
  _require_clone "$root" >/dev/null || exit 1
  [ -n "$(_version "$root")" ] || _die "$root/.claude-plugin/plugin.json has no version"
  echo "baton $(_version "$root") for kiro, from $root"
  _build_power "$root"
  local out; out="$(kiro-cli powers install "$STAGE" 2>&1)" || _die "kiro-cli powers install failed: $out"
  echo "  power: $out"
  _put "$HOOKS_FILE" "$(_hooks_json "$root")" "hooks"
  _put "$POINTER" "$root" "locate pointer"
  if ! _trust_all_accepted; then
    echo "  note: kiro asks to confirm --trust-all-tools on every launch until '$TRUST_KEY' is set, so an"
    echo "        unattended worker (handoff.dangerous) stops at that prompt. To accept it once for this"
    echo "        machine: kiro-cli settings $TRUST_KEY true"
  fi
}

_update() {
  local root top branch def before after
  root="$(_root)"
  top="$(_require_clone "$root")" || exit 1
  before="$(_version "$root")"
  branch="$(git -C "$top" symbolic-ref --quiet --short HEAD 2>/dev/null)"
  def="$(git -C "$top" symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null)"; def="${def#origin/}"
  if [ -z "$branch" ] || [ "$branch" != "${def:-main}" ]; then
    echo "not pulling $top: it is on ${branch:-a detached HEAD}, not ${def:-main}"
  elif [ -n "$(git -C "$top" status --porcelain 2>/dev/null)" ]; then
    echo "not pulling $top: it has local changes"
  else
    git -C "$top" pull --ff-only --quiet 2>&1 || echo "git pull in $top failed; reinstalling what is checked out"
  fi
  after="$(_version "$root")"
  [ "$before" = "$after" ] && echo "baton is at $after" || echo "baton $before → $after"
  _install
}

# One check object.
_chk() { jq -cn --arg n "$1" --arg s "$2" --arg d "$3" --arg f "${4:-}" \
  '{name:$n, status:$s, detail:$d} + (if $f == "" then {} else {fix:$f} end)'; }

_health() {
  local root want have hooks_want checks=()
  root="$(_root)"; want="$(_version "$root")"
  if command -v kiro-cli >/dev/null 2>&1; then
    checks+=("$(_chk kiro-cli ok "$(kiro-cli --version 2>/dev/null | head -1) → $(command -v kiro-cli)")")
    if kiro-cli whoami >/dev/null 2>&1; then checks+=("$(_chk login ok "signed in")")
    else checks+=("$(_chk login fail "not signed in" "kiro-cli login")"); fi
  else
    checks+=("$(_chk kiro-cli fail "not installed" "brew install --cask kiro-cli")")
    checks+=("$(_chk login skip "needs kiro-cli")")
  fi
  have="$(jq -r '.version // empty' "$POWER_DIR/plugin.json" 2>/dev/null)"
  if [ -z "$have" ]; then checks+=("$(_chk power fail "the baton power is not installed" "agent.sh install")")
  elif [ "$have" = "$want" ]; then checks+=("$(_chk power ok "baton $have → $POWER_DIR")")
  else checks+=("$(_chk power warn "the installed power is baton $have, this baton is $want" "agent.sh update")"); fi
  hooks_want="$(_hooks_json "$root")"
  if [ ! -f "$HOOKS_FILE" ]; then checks+=("$(_chk hooks fail "$HOOKS_FILE is missing: baton's hooks are off" "agent.sh install")")
  elif [ "$(jq -S . "$HOOKS_FILE" 2>/dev/null)" = "$(jq -S . <<<"$hooks_want")" ]; then
    checks+=("$(_chk hooks ok "$HOOKS_FILE → $root/hooks/run")")
  else checks+=("$(_chk hooks fail "$HOOKS_FILE does not run this baton's hooks/run" "agent.sh install")"); fi
  if [ "$(cat "$POINTER" 2>/dev/null)" = "$root" ]; then checks+=("$(_chk pointer ok "$POINTER → $root")")
  else checks+=("$(_chk pointer fail "$POINTER does not name $root, so skills may find another baton" "agent.sh install")"); fi
  if _trust_all_accepted; then checks+=("$(_chk trust-all ok "$TRUST_KEY is set")")
  else checks+=("$(_chk trust-all warn "kiro confirms --trust-all-tools on every launch, so an unattended worker stops at that prompt" "kiro-cli settings $TRUST_KEY true")"); fi
  printf '%s\n' "${checks[@]}" | jq -cs '{checks: .}'
}

# The freshness object (references/agent.md). There is no RUNNING version apart from INSTALLED: a
# kiro session reads each skill from the installed power when it is invoked, so what is installed
# is what runs. LATEST is read from the clone's ORIGIN default branch, never its working tree,
# for the reason freshness/claude-code.sh gives: a clone parked on a branch advertises that
# branch's version as if it were released.
_freshness() {
  local fetch="$1" root top prefix def latest="" installed warns=() state action cmd branch
  root="$(_root)"
  installed="$(jq -r '.version // empty' "$POWER_DIR/plugin.json" 2>/dev/null)"
  if top="$(git -C "$root" rev-parse --show-toplevel 2>/dev/null)"; then
    prefix="$(git -C "$root" rev-parse --show-prefix 2>/dev/null)"
    [ "$fetch" = no ] || git -C "$top" fetch --quiet origin 2>/dev/null \
      || warns+=("could not fetch origin in $top; LATEST is as of the last fetch")
    def="$(git -C "$top" symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null)"
    if [ -n "$def" ]; then
      latest="$(git -C "$top" show "$def:${prefix}.claude-plugin/plugin.json" 2>/dev/null | jq -r '.version // empty' 2>/dev/null)"
      branch="$(git -C "$top" symbolic-ref --quiet --short HEAD 2>/dev/null)"
      [ "$branch" = "${def#origin/}" ] \
        || warns+=("the clone $top is on '${branch:-a detached HEAD}', not ${def#origin/}: agent.sh update will not pull it, and an install from it installs that branch's skills")
    else
      warns+=("$top has no origin default branch (refs/remotes/origin/HEAD), so there is nothing to compare against; git -C $top remote set-head origin --auto")
    fi
  else
    warns+=("$root is not in a git clone, so there is no channel to compare against")
  fi
  if [ -z "$installed" ]; then
    state=not-installed; action=install; cmd="$root/scripts/agent.sh --type kiro install"
  elif [ -n "$latest" ] && [ "$latest" != "$installed" ]; then
    state=update-available; action=update; cmd="$root/scripts/agent.sh --type kiro update"
  elif [ -z "$latest" ]; then
    state=unknown; action=investigate; cmd=""
  else
    state=current; action=none; cmd=""
  fi
  jq -cn --arg i "$installed" --arg l "$latest" --arg s "$state" --arg a "$action" --arg c "$cmd" \
    --arg w "$(printf '%s\n' ${warns[@]+"${warns[@]}"})" '
    {running: $i, installed: $i, latest: $l, state: $s, action: $a, command: $c,
     running_drift: (if $i == "" then "unknown" else "none" end),
     warnings: ($w | split("\n") | map(select(. != "")))}'
}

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
    # Both roles get a first prompt. A worker is also oriented by the SessionStart hook; the
    # prompt is the backup when the hooks file is missing or the binary is not installed.
    case "$ROLE" in
      home)   [ -n "$HAVE_PROMPT" ] || PROMPT="run baton-session-start" ;;
      worker) [ -n "$HAVE_PROMPT" ] || PROMPT="run baton-resume" ;;
      *) _die "launch-argv: --role must be home or worker" ;;
    esac
    # --v3: the engine is otherwise implicit (a 2.0 user is asked to choose first).
    # --trust-workspace: every worktree is a new folder, and kiro asks to trust each one.
    jq -cn --arg p "$PROMPT" --arg u "$UNATTENDED" --arg a "$(_cfg agent)" --arg m "$(_cfg model)" '
      (["--v3", "--trust-workspace"]
       + (if $a == "" then [] else ["--agent", $a] end)
       + (if $m == "" then [] else ["--model", $m] end)
       + (if $u == "" then [] else ["--trust-all-tools"] end)) as $args
      | {argv: (["kiro-cli", "chat"] + $args + (if $p == "" then [] else [$p] end)), args: $args}'
    ;;

  resume-argv)
    [ $# -eq 1 ] && [ -n "$1" ] || _die "usage: resume-argv <session-id>"
    case "$1" in -*) _die "resume-argv: '$1' is not a session id" ;; esac
    # Folder trust is not saved by --trust-workspace, so a resume asks again without it.
    jq -cn --arg id "$1" '{argv: ["kiro-cli", "chat", "--trust-workspace", "--resume-id", $id],
                           args: ["--trust-workspace"]}'
    ;;

  install) [ $# -eq 0 ] || _die "install takes no arguments"; _install ;;
  update)  [ $# -eq 0 ] || _die "update takes no arguments"; _update ;;
  health)  [ $# -eq 0 ] || _die "health takes no arguments"; _health ;;

  capabilities)
    jq -cn '{background_agents: false, scheduler: false, hook_context_format: "stdout",
             shell_tool_names: ["execute_bash"], modal_ask_tools: [],
             transcripts: "kiro-jsonl"}'
    ;;

  skill-ref)
    [ $# -eq 1 ] && [[ "$1" =~ ^[a-z0-9][a-z0-9-]*$ ]] || _die "usage: skill-ref <skill-name>"
    printf 'baton-%s\n' "$1"
    ;;

  sessions)
    # baton's state directory, as for every agent (kiro's `event` hooks write it); live leases it
    # doesn't know (a session started before the install) are added from kiro's own files, status
    # `unknown`. The state
    # directory wins for a session both know. Either source alone is enough to answer.
    [ $# -eq 0 ] || _die "sessions takes no arguments"
    [ -z "${BATON_SESSIONS_TYPE:-}" ] || exec "$BATON_ROOT/scripts/sessions.sh" list
    ST="$(BATON_SESSIONS_TYPE=state "$BATON_ROOT/scripts/sessions.sh" list)" || ST=""
    KL="$(BATON_SESSIONS_TYPE=kiro "$BATON_ROOT/scripts/sessions.sh" list)" || KL=""
    [ -n "$ST$KL" ] || _die "neither baton's state directory nor kiro's session files could be read"
    jq -cn --argjson st "${ST:-[]}" --argjson kl "${KL:-[]}" \
      '$st + [ $kl[] | select(.id as $i | all($st[]; .id != $i)) ]'
    ;;

  freshness)
    FETCH=yes
    while [ $# -gt 0 ]; do
      case "$1" in
        --no-fetch) FETCH=no; shift ;;
        # Accepted and ignored: a kiro session runs the installed power, so RUNNING is INSTALLED.
        --running) [ $# -ge 2 ] || _die "freshness: --running needs a value"; shift 2 ;;
        *) _die "freshness: unknown argument '$1'" ;;
      esac
    done
    _freshness "$FETCH"
    ;;

  "") _die "no verb given" ;;
  *) _die "unknown verb '$VERB'" ;;
esac
