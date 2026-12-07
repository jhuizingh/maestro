#!/usr/bin/env bash
# baton — run every hook test against baton-hook as Claude Code and as kiro; then the kiro-only
# behaviour, the hooks/run shim and baton:doctor's check of the binary.
#
# The binary is $BATON_HOOK_BIN, else built with cargo from this checkout. Hermetic otherwise:
# each test makes its own repos. Needs git, yq, jq (and cargo, without BATON_HOOK_BIN). Exit 0 = all
# passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SHIM="$HERE/../hooks/run"

if [ -z "${BATON_HOOK_BIN:-}" ]; then
  cargo build -q --manifest-path "$ROOT/Cargo.toml" -p baton-hook || { echo "cargo build failed" >&2; exit 2; }
  BATON_HOOK_BIN="$ROOT/target/debug/baton-hook"
fi
[ -x "$BATON_HOOK_BIN" ] || { echo "not executable: $BATON_HOOK_BIN" >&2; exit 2; }
export BATON_HOOK_BIN

PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }

for t in session-start-hook guard-primary-clone guard-foreign-worktree; do
  for impl in claude-code kiro; do
    if out="$(HOOK_IMPL="$impl" bash "$HERE/test-$t.sh" 2>&1)"; then
      _ok "test-$t.sh as $impl: $(tail -1 <<<"$out")"
    else
      _bad "test-$t.sh as $impl" "$(grep -A1 '❌' <<<"$out" | head -20)"
    fi
  done
done

TMP="$(mktemp -d)" || { echo "mktemp -d failed" >&2; exit 2; }
TMP="$(cd "$TMP" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP" XDG_STATE_HOME="$TMP/state"
unset BATON_SESSION_DIR CLAUDE_PROJECT_DIR KIRO_SESSION_ID TMUX TMUX_PANE

echo "kiro: session start is said once, on SessionStart or the first prompt"
export BATON_WORKSPACES="$TMP/ws"
git init -q "$TMP/ws" && git -C "$TMP/ws" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m x
printf 'name: one\ndefault: true\ntask_tracking:\n  type: beads\n  dir: %s/tracker\n' "$TMP" >"$TMP/ws/context.yaml"
_kiro() { # $1 = event, $2 = session id
  (cd "$TMP/ws" && jq -cn --arg e "$1" --arg s "$2" --arg d "$TMP/ws" \
    '{hook_event_name:$e,session_id:$s,cwd:$d} | if $s == "" then del(.session_id) else . end' \
    | "$SHIM" kiro session-start)
}
_said()   { case "$2" in *"context one"*) _ok "$1" ;; *) _bad "$1" "got '$2'" ;; esac; }
_silent() { if [ -z "$2" ]; then _ok "$1"; else _bad "$1" "got '$2'"; fi; }
_said   "the first prompt of a session"           "$(_kiro UserPromptSubmit sess_a)"
_silent "then its SessionStart"                   "$(_kiro SessionStart sess_a)"
_silent "and its next prompt"                     "$(_kiro UserPromptSubmit sess_a)"
_said   "SessionStart first, in another session"  "$(_kiro SessionStart sess_b)"
_silent "then its first prompt"                   "$(_kiro UserPromptSubmit sess_b)"
_said   "a resume: a prompt is all that fires"    "$(_kiro UserPromptSubmit sess_c)"
_said   "SessionStart with no session id"         "$(_kiro SessionStart "")"
_silent "a prompt with no session id"             "$(_kiro UserPromptSubmit "")"
_said   "the id from KIRO_SESSION_ID"             "$(KIRO_SESSION_ID=sess_d _kiro UserPromptSubmit "")"
_silent "…once"                                   "$(KIRO_SESSION_ID=sess_d _kiro UserPromptSubmit "")"
OUT="$(_kiro SessionStart sess_e)"
if jq -e . <<<"$OUT" >/dev/null 2>&1; then _bad "kiro gets plain text, not JSON" "$OUT"
else _ok "kiro gets plain text, not JSON"; fi
OUT="$(cd "$TMP/ws" && "$SHIM" claude-code session-start <<<'{"hook_event_name":"SessionStart","session_id":"s1"}')"
OUT2="$(cd "$TMP/ws" && "$SHIM" claude-code session-start <<<'{"hook_event_name":"SessionStart","session_id":"s1"}')"
if [ -n "$OUT" ] && [ "$OUT" = "$OUT2" ]; then _ok "Claude Code is answered every time (resume, compaction)"
else _bad "Claude Code is answered every time (resume, compaction)" "'$OUT' then '$OUT2'"; fi

echo "the shim, with no binary"
_nobin() { # $1 = agent, $2 = sub, $3 = payload
  BATON_HOOK_BIN="$TMP/none" PATH=/usr/bin:/bin "$SHIM" "$1" "$2" <<<"$3"
}
P='{"session_id":"sess_x","tool_name":"Bash","cwd":"/","tool_input":{"command":"git checkout -b x"}}'
OUT="$(_nobin claude-code pre-tool "$P" 2>&1)"; RC=$?
if [ "$RC" = 0 ] && jq -e '.systemMessage | contains("baton:doctor")' <<<"$OUT" >/dev/null 2>&1
then _ok "allows, and says so once (Claude Code: systemMessage)"; else _bad "allows, and says so once" "rc $RC: $OUT"; fi
OUT="$(_nobin claude-code pre-tool "$P" 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ]; then _ok "…and only once per session"; else _bad "…and only once per session" "rc $RC: $OUT"; fi
OUT="$(_nobin kiro session-start '{"session_id":"sess_y"}' 2>/dev/null)"
case "$OUT" in "baton: "*doctor*) _ok "kiro session start: plain stdout" ;; *) _bad "kiro session start: plain stdout" "$OUT" ;; esac
OUT="$(_nobin kiro pre-tool '{"session_id":"sess_z"}' 2>&1 >/dev/null)"; RC=$?
case "$RC:$OUT" in "0:baton: "*doctor*) _ok "kiro pre-tool: stderr, allowed" ;; *) _bad "kiro pre-tool: stderr, allowed" "rc $RC: $OUT" ;; esac
OUT="$(_nobin claude-code pre-tool '{"tool_name":"Bash"}' 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ]; then _ok "silent with no session id"; else _bad "silent with no session id" "rc $RC: $OUT"; fi

echo "the binary"
OUT="$("$BATON_HOOK_BIN" --version)"
WANT="baton-hook $(jq -r .version "$HERE/../.claude-plugin/plugin.json")"
if [ "$OUT" = "$WANT" ]; then _ok "--version matches the plugin ($OUT)"; else _bad "--version matches the plugin" "'$OUT' vs '$WANT'"; fi
_skew() { "$BATON_HOOK_BIN" --baton-root "$HERE/.." --plugin-version 99.0.0 claude-code pre-tool <<<"$1" 2>&1; }
OUT="$(_skew '{"session_id":"sk1","tool_name":"Bash","cwd":"/","tool_input":{"command":"git checkout -b x"}}')"; RC=$?
if [ "$RC" = 0 ] && jq -e '.systemMessage | contains("99.0.0")' <<<"$OUT" >/dev/null 2>&1
then _ok "refuses another plugin major, allowing the call"; else _bad "refuses another plugin major" "rc $RC: $OUT"; fi
OUT="$(_skew '{"session_id":"sk1"}')"
if [ -z "$OUT" ]; then _ok "…and says so once per session"; else _bad "…and says so once per session" "$OUT"; fi
mkdir -p "$TMP/p7/.claude-plugin" "$TMP/p7/hooks" && cp "$SHIM" "$TMP/p7/hooks/run"
echo '{"version":"7.0.0"}' >"$TMP/p7/.claude-plugin/plugin.json"
OUT="$("$TMP/p7/hooks/run" kiro pre-tool <<<'{"session_id":"sk2"}' 2>&1 >/dev/null)"; RC=$?
case "$RC:$OUT" in "0:"*"plugin 7.0.0"*) _ok "reads the plugin's version itself, through the shim" ;;
  *) _bad "reads the plugin's version itself, through the shim" "rc $RC: $OUT" ;; esac
"$BATON_HOOK_BIN" codex pre-tool </dev/null >/dev/null 2>&1; RC=$?
if [ "$RC" = 1 ]; then _ok "an unknown agent is a usage error, not a block"; else _bad "an unknown agent is a usage error" "rc $RC"; fi
OUT="$("$BATON_HOOK_BIN" claude-code pre-tool <<<'{"tool_name":"Bash","tool_input":{"command":"git checkout -b x"}}' 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ]; then _ok "no baton root: allows"; else _bad "no baton root: allows" "rc $RC: $OUT"; fi

echo "the state directory (event and state)"
SD="$XDG_STATE_HOME/baton/contexts/one"
OUT="$(cd "$TMP/ws" && "$SHIM" claude-code event <<<"{\"hook_event_name\":\"SessionStart\",\"session_id\":\"ev1\",\"cwd\":\"$TMP/ws\"}" 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ] && [ "$(jq -r '.role + " " + .status' "$SD/sessions/ev1.json" 2>/dev/null)" = "home idle" ]
then _ok "event: a home session start writes its session file, silently"; else _bad "event: home session start" "rc $RC: $OUT"; fi
OUT="$(cd "$TMP/ws" && "$SHIM" claude-code event <<<'{"hook_event_name":"Stop","session_id":"ev1","last_assistant_message":"done"}' 2>&1)"
if [ -z "$OUT" ] && [ "$(jq -r .kind "$SD/events/_home.jsonl" | paste -sd, -)" = "session-start,turn-end" ]
then _ok "event: lines go to the home log"; else _bad "event: lines go to the home log" "$OUT"; fi
# The session start found no context.json, so it asked for a refresh (state.sh, detached) and left
# the mark that keeps the next hooks from asking again for a while.
if [ -e "$SD/.refresh.asked" ]; then _ok "event: stale state files ask for a refresh"
else _bad "event: stale state files ask for a refresh" "no $SD/.refresh.asked"; fi
export BATON_STATE_REFRESH=off   # the rest is not about it
OUT="$(cd "$TMP" && "$SHIM" claude-code event <<<"{\"hook_event_name\":\"SessionStart\",\"session_id\":\"ev2\",\"cwd\":\"$TMP\"}" 2>&1)"
if [ -z "$OUT" ] && [ ! -e "$SD/sessions/ev2.json" ]; then _ok "event: outside every context (only the default matches), nothing is written"
else _bad "event: outside every context" "$OUT"; fi
OUT="$(BATON_HOOK_BIN=/usr/bin/false "$SHIM" claude-code event <<<'{}' 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ]; then _ok "event: a failing binary never surfaces as a hook error"; else _bad "event: a failing binary" "rc $RC: $OUT"; fi

echo "the launch step (hooks/run launch): a provisional record, then the agent"
_launch() { (cd "$TMP/ws" && "$SHIM" launch --agent claude-code --dir "$TMP/ws" -- sh -c 'echo "$$"; ls "$1"' _ "$SD/launches" 2>&1); }
OUT="$(_launch)"; LPID="$(head -1 <<<"$OUT")"
if [ "$(sed -n 2p <<<"$OUT")" = "_home_pid$LPID.json" ]; then _ok "the record is written before the command runs, as that command's pid"
else _bad "the record is written before the command runs" "$OUT"; fi
L="$SD/launches/_home_pid$LPID.json"
if [ "$(jq -r '[.status, .role, .agent, .pid, .launch_dir == $d] | join(" ")' --arg d "$TMP/ws" "$L" 2>/dev/null)" = "launching home claude-code $LPID true" ]
then _ok "it says what was launched, where"; else _bad "it says what was launched, where" "$(cat "$L" 2>&1)"; fi
(cd "$TMP/ws" && "$SHIM" claude-code event <<<"{\"hook_event_name\":\"SessionStart\",\"session_id\":\"ev4\",\"cwd\":\"$TMP/ws\"}" >/dev/null 2>&1)
if [ -e "$SD/sessions/ev4.json" ] && [ ! -e "$L" ]; then _ok "the agent's session start takes it over: one session file, no record left"
else _bad "the session start takes it over" "$(ls "$SD/sessions" "$SD/launches" 2>&1)"; fi
OUT="$(cd "$TMP/ws" && BATON_HOOK_BIN=/usr/bin/false "$SHIM" launch --agent claude-code --dir "$TMP/ws" -- echo started 2>&1)"; RC=$?
if [ "$RC:$OUT" = "0:started" ]; then _ok "a failing binary still starts the agent"; else _bad "a failing binary still starts the agent" "rc $RC: $OUT"; fi
OUT="$(cd "$TMP/ws" && BATON_HOOK_BIN="$TMP/none" PATH=/usr/bin:/bin "$SHIM" launch --agent claude-code --dir "$TMP/ws" --newer x -- echo started 2>&1)"; RC=$?
if [ "$RC:$OUT" = "0:started" ]; then _ok "so does no binary, and an option it doesn't know"; else _bad "no binary, unknown option" "rc $RC: $OUT"; fi
echo "baton:start's record (hooks/run launch --record-only), then the launch step: one record"
git -C "$TMP/ws" worktree add -q "$TMP/ws-worktrees/t-1" -b t-1
printf 'leaf=t-1\nbranch=t-1\n' >"$(git -C "$TMP/ws-worktrees/t-1" rev-parse --absolute-git-dir)/baton-identity"
WL="$SD/launches/t-1.json"
OUT="$(TMUX_PANE=%77 "$SHIM" launch --agent claude-code --dir "$TMP/ws-worktrees/t-1" --record-only 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ] && [ "$(jq -r '[.role, .leaf, .pid, .tmux] | map(tostring) | join(" ")' "$WL" 2>/dev/null)" = "worker t-1 null null" ]
then _ok "--record-only writes the task's record with no seat, even run from a pane"; else _bad "--record-only writes a seatless record" "rc $RC: $OUT $(cat "$WL" 2>&1)"; fi
AT="$(jq -r .launched_at "$WL" 2>/dev/null)"
OUT="$(cd "$TMP/ws-worktrees/t-1" && "$SHIM" launch --agent claude-code --dir "$TMP/ws-worktrees/t-1" -- sh -c 'echo "$$"; ls "$1"' _ "$SD/launches" 2>&1)"
WPID="$(head -1 <<<"$OUT")"
if [ "$(sed -n '2,$p' <<<"$OUT" | paste -sd, -)" = "t-1.json" ] \
   && [ "$(jq -r '[.pid, .launched_at] | join(" ")' "$WL")" = "$WPID $AT" ]
then _ok "the launch step fills in the seat on the same record, keeping its age"; else _bad "the launch step fills in the seat" "$OUT $(cat "$WL" 2>&1)"; fi
"$SHIM" launch --agent claude-code --dir "$TMP/ws-worktrees/t-1" --record-only >/dev/null 2>&1
if [ "$(jq -r .pid "$WL")" = "$WPID" ]; then _ok "a later --record-only keeps the seat"; else _bad "a later --record-only keeps the seat" "$(cat "$WL")"; fi
OUT="$("$SHIM" launch --agent claude-code --dir "$TMP/ws" --record-only 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$(ls "$SD/launches" | grep _home_)" ]; then _ok "--record-only for a home launch writes nothing"
else _bad "--record-only for a home launch writes nothing" "rc $RC: $(ls "$SD/launches")"; fi
OUT="$(BATON_HOOK_BIN="$TMP/none" PATH=/usr/bin:/bin "$SHIM" launch --agent claude-code --dir "$TMP/ws" --record-only 2>&1)"; RC=$?
if [ "$RC:$OUT" = "0:" ]; then _ok "--record-only with no binary: silent, exit 0"; else _bad "--record-only with no binary" "rc $RC: $OUT"; fi
"$SHIM" launch --agent claude-code --dir "$TMP/ws" --record-only -- echo x >/dev/null 2>&1; RC=$?
if [ "$RC" = 2 ]; then _ok "--record-only with a command is a usage error"; else _bad "--record-only with a command" "rc $RC"; fi
"$SHIM" launch --agent claude-code --dir "$TMP/ws" >/dev/null 2>&1; RC=$?
if [ "$RC" = 2 ]; then _ok "no command after -- is a usage error"; else _bad "no command after --" "rc $RC"; fi
OUT="$("$SHIM" state write --context one --leaf t-1 --step start --tracker '{"id":"t-1","title":"A task","status":"open"}')"; RC=$?
if [ "$RC" = 0 ] && [ "$(jq -r .result <<<"$OUT")" = created ] && [ "$(jq -r .tracker.title "$SD/tasks/t-1.json")" = "A task" ]
then _ok "state write: creates the task file"; else _bad "state write" "rc $RC: $OUT"; fi
OUT="$("$SHIM" state remove --context one --leaf t-1)"; RC=$?
if [ "$RC" = 0 ] && [ ! -e "$SD/tasks/t-1.json" ] && [ ! -e "$SD/events/t-1.jsonl" ]; then _ok "state remove: the task's files go"
else _bad "state remove" "rc $RC: $OUT"; fi
OUT="$(BATON_HOOK_BIN="$TMP/none" PATH=/usr/bin:/bin "$SHIM" state write --context one --leaf t-2 2>&1)"; RC=$?
if [ "$RC" = 0 ] && [ -z "$OUT" ]; then _ok "state with no binary: skipped silently"; else _bad "state with no binary" "rc $RC: $OUT"; fi

echo "hook-binary.sh (baton:doctor's check)"
HB="$HERE/hook-binary.sh"
WANT="$(jq -r .version "$HERE/../.claude-plugin/plugin.json")"
_fake() { printf '#!/bin/sh\necho "baton-hook %s"\n' "$2" >"$1" && chmod +x "$1"; }
_status() { # $1 = what, $2 = wanted status; env set by the caller
  local out; out="$(PATH=/usr/bin:/bin "$HB" check)"
  if [ "$(jq -r .status <<<"$out")" = "$2" ]; then _ok "$1"; else _bad "$1" "$out"; fi
}
mkdir -p "$TMP/bin"
_fake "$TMP/bin/same" "$WANT"; _fake "$TMP/bin/minor" "${WANT%%.*}.999.0"; _fake "$TMP/bin/major" "99.0.0"
BATON_HOOK_BIN="$TMP/none"      _status "missing: fail (the hooks are off)"  fail
BATON_HOOK_BIN="$TMP/bin/same"  _status "the plugin's version: ok"           ok
BATON_HOOK_BIN="$TMP/bin/minor" _status "another minor: warn"                warn
BATON_HOOK_BIN="$TMP/bin/major" _status "another major: fail"                fail
mkdir -p "$HOME/.cargo/bin"; _fake "$HOME/.cargo/bin/baton-hook" "$WANT"
BATON_HOOK_BIN="" _status "found in ~/.cargo/bin, as the shim finds it"  ok
export CLAUDE_CONFIG_DIR="$TMP/claude"; mkdir -p "$CLAUDE_CONFIG_DIR/plugins"
unset BATON_HOOK_REV
OUT="$(BATON_HOOK_REPO=https://example.com/r "$HB" check)"
if [ "$(jq -r .install <<<"$OUT")" = "cargo install --locked --force --git https://example.com/r baton-hook" ] \
  && jq -e '.pin | test("main HEAD")' <<<"$OUT" >/dev/null; then
  _ok "no install record: builds main HEAD, and pin says so"
else _bad "no install record: builds main HEAD, and pin says so" "$OUT"; fi
# The install record: this plugin's entry (matched on installPath, through a symlink) and another's.
SHA=0123456789abcdef0123456789abcdef01234567; OTHER=fedcba9876543210fedcba9876543210fedcba98
ln -s "$HERE/.." "$TMP/plugin-link"; mkdir -p "$TMP/other-plugin"
jq -n --arg mine "$TMP/plugin-link" --arg other "$TMP/other-plugin" --arg s "$SHA" --arg o "$OTHER" \
  '{plugins:{"baton@maestro":[{scope:"project",installPath:$other,gitCommitSha:$o},
                              {scope:"user",installPath:$mine,gitCommitSha:$s}]}}' \
  >"$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
OUT="$(BATON_HOOK_REPO=https://example.com/r "$HB" check)"
if [ "$(jq -r .install <<<"$OUT")" = "cargo install --locked --force --git https://example.com/r --rev $SHA baton-hook" ] \
  && jq -e --arg s "$SHA" '.pin | contains($s)' <<<"$OUT" >/dev/null; then
  _ok "install pins --rev to this plugin's installed commit"
else _bad "install pins --rev to this plugin's installed commit" "$OUT"; fi
OUT="$(BATON_HOOK_REV='abc1234;touch x' "$HB" check | jq -r .install)"
if [[ "$OUT" != *--rev* ]]; then _ok "a non-hex rev is never put in the command"; else _bad "a non-hex rev" "$OUT"; fi
mkdir -p "$TMP/cargo-bin"; printf '#!/bin/sh\necho "cargo $*" >"%s/cargo-args"\n' "$TMP" >"$TMP/cargo-bin/cargo"
chmod +x "$TMP/cargo-bin/cargo"
PATH="$TMP/cargo-bin:/usr/bin:/bin" BATON_HOOK_REPO=https://example.com/r "$HB" install 2>/dev/null
OUT="$(cat "$TMP/cargo-args" 2>/dev/null)"
if [ "$OUT" = "cargo install --locked --force --git https://example.com/r --rev $SHA baton-hook" ]; then
  _ok "install runs the pinned command"
else _bad "install runs the pinned command" "$OUT"; fi
unset CLAUDE_CONFIG_DIR

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
