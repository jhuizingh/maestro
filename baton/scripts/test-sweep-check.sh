#!/usr/bin/env bash
# baton — tests for scripts/sweep-check.sh and the scripts/sessions.sh seam.
#
# Hermetic: the tasks are records in a private state directory (references/state.md), read through
# the real baton-hook binary (built here unless BATON_HOOK_BIN names one). The sweep reads no
# tracker and no forge: the context's tracker is a fake backend (`memo`) that refuses and logs
# every call, and `bd`, `gh`, `tracker.sh` and `forge.sh` are shadowed on PATH by fakes that do the
# same, so a stray call by name never reaches a real one and shows up. Sessions come from a fake backend. Nothing touches a real tracker, session, state directory or network. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 2; }
command -v git >/dev/null 2>&1 || { echo "git is required" >&2; exit 2; }

TMP="$(mktemp -d)"; TMP="$(cd -P "$TMP" && pwd)"
export BATON_STATE_WRITE_THROUGH=off  # tracker.sh's state write-through is test-tracker.sh's to test
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0

_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_has() { case "$2" in *"$3"*) _ok "$1" ;; *) _bad "$1" "'$2' does not contain '$3'" ;; esac; }
_hasnt() { case "$2" in *"$3"*) _bad "$1" "'$2' contains '$3'" ;; *) _ok "$1" ;; esac; }

unset CLAUDE_CODE_REMOTE BATON_TRACKER_RELAY BATON_RELAY_SESSION BEADS_DIR BATON_SESSIONS_TYPE
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
# PATH with every directory holding <tool> left out (a real baton-hook may be installed).
_path_without() { local d out=""; local IFS=:
  for d in $PATH; do [ -x "$d/$1" ] || out="${out:+$out:}$d"; done; printf '%s' "$out"; }

if [ -z "${BATON_HOOK_BIN:-}" ]; then
  cargo build -q --manifest-path "$HERE/../../Cargo.toml" -p baton-hook \
    || { echo "cargo build failed (set BATON_HOOK_BIN to use a built binary)" >&2; exit 2; }
  BATON_HOOK_BIN="$HERE/../../target/debug/baton-hook"
fi
export BATON_HOOK_BIN

S="$TMP/scripts"; mkdir -p "$S/tracker" "$S/sessions" "$S/agent" "$TMP/hooks" "$TMP/.claude-plugin"
cp "$HERE/tracker.sh" "$HERE/tracker-relay.sh" "$HERE/task-identity.sh" "$HERE/parked.sh" \
   "$HERE/sessions.sh" "$HERE/sweep-check.sh" "$HERE/agent.sh" "$S/"
cp "$HERE"/tracker/lib-*.sh "$S/tracker/"
cp "$HERE/sessions/claude-code.sh" "$HERE/sessions/state.sh" "$S/sessions/"
cp "$HERE/agent/claude-code.sh" "$HERE/agent/kiro.sh" "$S/agent/"
cp "$HERE/../hooks/run" "$TMP/hooks/run"; cp "$HERE/../.claude-plugin/plugin.json" "$TMP/.claude-plugin/"

# `memo`: every verb is logged and refused, so a test proves the sweep reads nothing from the
# tracker. `bd`, `gh`, `tracker.sh` and `forge.sh` on PATH do the same, ahead of any real one.
# (Shadowed, not removed: dropping each directory holding one would drop /usr/bin on Linux.)
cat >"$S/tracker/memo.sh" <<'EOF2'
#!/usr/bin/env bash
printf 'memo %s\n' "$*" >>"${BATON_TRACKER_DIR:?}/calls"; exit 1
EOF2
mkdir -p "$TMP/fakebin"
for t in bd gh tracker.sh forge.sh; do
  printf '#!/usr/bin/env bash\nprintf "%s %%s\\n" "$*" >>"%s/tracker/calls"; exit 1\n' "$t" "$TMP" >"$TMP/fakebin/$t"
  chmod +x "$TMP/fakebin/$t"
done
export PATH="$TMP/fakebin:$PATH"
cat >"$S/sessions/fake.sh" <<EOF2
#!/usr/bin/env bash
[ -f "$TMP/sessions.json" ] || exit 1
cat "$TMP/sessions.json"
EOF2
chmod +x "$S/tracker/memo.sh" "$S/sessions/fake.sh"
export BATON_SESSIONS_TYPE=fake

DB="$TMP/tracker"; mkdir -p "$DB"
CTXF="$TMP/ctx.json"
jq -n --arg d "$DB" --arg w "$TMP" '{name:"t", _workspace:$w, task_tracking:{type:"memo", dir:$d}}' >"$CTXF"
export XDG_STATE_HOME="$TMP/state"
SC="$XDG_STATE_HOME/baton/contexts/t"; mkdir -p "$SC/tasks" "$SC/sessions"

NOW=2026-06-15T12:00:00Z
RUN() { "$S/sweep-check.sh" --context "$CTXF" --now "$NOW" --today 2026-06-15 "$@"; }
reset() { rm -f "$SC"/tasks/* "$SC"/sessions/* "$SC/context.json"
          echo '[]' >"$TMP/sessions.json"; WHO=null; BL=0; }
# summary: context.json, with whoami.user $WHO (a JSON value), backlog count $BL (a JSON value) and
# the given active ids.
summary() { jq -n --argjson who "$WHO" --argjson bl "${BL:-0}" --argjson ids "${1:-[]}" '{schema:2, context:"t",
  whoami:{user:$who, source:null, observed_at:"2026-06-15T11:59:00Z"},
  tasks:{active:$ids, counts:{active:($ids|length), backlog:$bl, hidden:0, state_unknown:0},
         observed_at:"2026-06-15T11:59:00Z"},
  updated_at:"2026-06-15T11:59:00Z"}' >"$SC/context.json"; }
# tasks <json array of partial tasks>: a task record for each, as the state directory holds it,
# and the summary listing them. Tracker fields fill in fixed defaults; `decisions` and `branches`
# are their items (null: never read; default: read, none); `worktree` is the local work.
tasks() {
  local T
  rm -f "$SC"/tasks/*
  T="$(jq -c 'map({title: ("Title " + .id), status: "open", labels: [], assignee: null, state: null,
              updated_at: "2026-06-15T11:00:00Z", decisions: [], branches: []} + .)' <<<"$1")"
  jq -c '.[]' <<<"$T" | while IFS= read -r t; do
    jq --arg now "$NOW" '. as $t | {schema:2, leaf:.id, context:"t", kind:"task", agent:null, repo:null,
      branch:null, worktree:(.worktree // null),
      tracker: ($t | del(.id, .decisions, .branches, .worktree) + {observed_at:"2026-06-15T11:59:00Z"}),
      decisions: (if .decisions == null then null else {items:.decisions, observed_at:"2026-06-15T11:59:00Z"} end),
      branches: (if .branches == null then null else {items:.branches, observed_at:"2026-06-15T11:59:00Z"} end),
      last_prompt:null, last_message:null, last_tool:null,
      last_activity:{at:"2026-06-15T11:00:00Z", what:"start", source:"skill:start"}, workflow:null,
      created_at:"2026-06-15T10:00:00Z", updated_at:"2026-06-15T11:00:00Z"}' <<<"$t" >"$SC/tasks/$(jq -r .id <<<"$t").json"
  done
  summary "$(jq -c 'map(.id)' <<<"$T")"
}
kinds() { RUN --format json "$@" | jq -r '[.[] | .kind + ":" + .id] | join(" ")'; }

# Worktrees: sessions are placed on tasks by their records' `worktree`.
for w in t-1 t-closed other-9 plain; do mkdir -p "$TMP/wt-$w"; done
sess() { jq -n --arg c "$1" --arg s "$2" --arg w "${3:-}" \
  '{id:"s1", name:"n1", cwd:$c, status:$s, waiting_for:(if $w == "" then null else $w end)}'; }
W1="\"worktree\":\"$TMP/wt-t-1\""

echo "== nothing to report"
reset; tasks "[{\"id\":\"t-1\",$W1}]"
OUT="$(RUN)"; _eq "silent" "$OUT" ""; _eq "exit 0" "$(RUN >/dev/null; echo $?)" 0
tasks '[]'; _eq "no tasks at all" "$(RUN; echo $?)" 0

echo "== answered"
reset; tasks '[{"id":"t-1","labels":["needs-decision"],"state":{"state":"waiting-on-me"},
  "decisions":[{"id":"d1aaaaa","status":"answered","answered_at":"2026-06-15T09:00:00Z","question":"Which\nway?"},
               {"id":"d2aaaaa","status":"open","question":"Other"}]}]'
OUT="$(RUN)"
_eq "one line" "$(wc -l <<<"$OUT" | tr -d ' ')" 1
_has "decision, age and one-line question" "$OUT" "answered t-1 decision d1aaaaa answered 3h ago, not resolved: Which way?"
_hasnt "an open decision is not a problem" "$OUT" d2aaaaa
tasks '[{"id":"t-1","decisions":[{"id":"d1aaaaa","status":"answered","question":"q"}]}]'
_eq "only labelled tasks are asked" "$(RUN)" ""
tasks '[{"id":"t-1","labels":["needs-decision"],"status":"in_progress"}]'
_eq "label without a record is unknown" "$(kinds)" "unknown:t-1"
tasks '[{"id":"t-1","labels":["needs-decision"],"status":"in_progress","decisions":null}]'
_eq "decisions never read are unreadable" "$(kinds)" "unreadable:t-1"; RUN >/dev/null; _eq "and exits 2" "$?" 2
echo '{"schema":2,' >"$SC/tasks/t-1.json"
OUT="$(RUN)"; RC=$?
_has "a record that does not parse is unreadable" "$OUT" "unreadable - a state file could not be read, so its task was not checked: tasks/t-1.json"
_eq "and exits 2" "$RC" 2

echo "== prompt"
reset; tasks "[{\"id\":\"t-1\",\"state\":{\"state\":\"working\",\"at\":\"2026-06-15T11:00:00Z\"},$W1},
               {\"id\":\"t-closed\",\"status\":\"closed\",\"worktree\":\"$TMP/wt-t-closed\"}]"
jq -s . <(sess "$TMP/wt-t-1" waiting "permission prompt") >"$TMP/sessions.json"
OUT="$(RUN)"; _has "waiting session" "$OUT" "prompt t-1 session n1 is waiting at a prompt (permission prompt)"
mkdir -p "$TMP/wt-t-1/sub"; jq -s . <(sess "$TMP/wt-t-1/sub" waiting) >"$TMP/sessions.json"
_eq "from a subdirectory" "$(kinds)" "prompt:t-1"
jq -s . <(sess "$TMP/wt-t-1" idle) >"$TMP/sessions.json"; _eq "an idle session is not" "$(kinds)" ""
jq -s . <(sess "$TMP/wt-t-closed" waiting) >"$TMP/sessions.json"
_eq "a closed task's is" "$(kinds)" "prompt:t-closed"; _has "and says so" "$(RUN)" "and the task is closed — Title t-closed"
jq -s . <(sess "$TMP/wt-t-1-other" waiting) >"$TMP/sessions.json"; _eq "a sibling path is not inside" "$(kinds)" ""
# Another context's task: its record is in that context's directory.
mkdir -p "$XDG_STATE_HOME/baton/contexts/u/tasks"
jq --arg w "$TMP/wt-other-9" '.leaf = "other-9" | .context = "u" | .worktree = $w' "$SC/tasks/t-1.json" \
  >"$XDG_STATE_HOME/baton/contexts/u/tasks/other-9.json"
jq -s . <(sess "$TMP/wt-other-9" waiting) >"$TMP/sessions.json"; _eq "another context's is not" "$(kinds)" ""
jq -s . <(jq '. + {leaf:"other-9", context:"u"}' <(sess /x waiting)) >"$TMP/sessions.json"
_eq "nor one its backend placed there" "$(kinds)" ""
jq -s . <(jq '. + {leaf:"t-1", context:"t"}' <(sess /x waiting)) >"$TMP/sessions.json"
_eq "a backend's own placement wins over cwd" "$(kinds)" "prompt:t-1"
jq -s . <(sess "$TMP/wt-plain" waiting) <(sess "$TMP" waiting) <(sess "$TMP/gone" waiting) <(sess "" waiting) >"$TMP/sessions.json"
_eq "a session outside a task worktree is not" "$(kinds)" ""
WHO='"Pat"'; tasks "[{\"id\":\"t-1\",\"assignee\":\"Sam\",$W1}]"
jq -s . <(sess "$TMP/wt-t-1" waiting) >"$TMP/sessions.json"; _eq "somebody else's task still counts" "$(kinds)" "prompt:t-1"

echo "== overdue"
reset; tasks '[{"id":"a","state":{"state":"blocked","until":"2026-06-14"}},
               {"id":"b","state":{"state":"waiting-until","until":"2026-06-15"}},
               {"id":"c","state":{"state":"waiting-until","until":"2026-01-02"}},
               {"id":"d","state":{"state":"paused","until":"2026-01-02"}},
               {"id":"e","state":{"state":"blocked","until":"soon"}}]'
_eq "past only; today, paused and malformed are not" "$(kinds)" "overdue:a overdue:c"
tasks '[{"id":"p","labels":["keep-task-open"],"status":"in_progress",
         "branches":[{"repo":"r","branch":"x","keep_task_open":"yes","waiting_on":"the vendor","until":"2026-06-01"}]},
        {"id":"q","labels":["keep-task-open"]}]'
OUT="$(RUN)"; _has "parked past its date" "$OUT" "overdue p parked, waiting on the vendor (until 2026-06-01)"
_eq "only the overdue one" "$(kinds)" "overdue:p"
tasks '[{"id":"p","labels":["keep-task-open"],"state":{"state":"waiting-until","until":"2026-06-02"},
         "branches":[{"repo":"r","branch":"x","keep_task_open":"yes","waiting_on":"the vendor","until":"2026-06-01"}]}]'
_eq "declared and parked is one line" "$(kinds)" "overdue:p"
tasks '[{"id":"q","labels":["keep-task-open"],"branches":null}]'
_eq "branches never read are unreadable" "$(kinds)" "unreadable:q"

echo "== stalled"
reset; tasks "[{\"id\":\"t-1\",\"state\":{\"state\":\"working\",\"at\":\"2026-06-15T07:00:00Z\"},\"updated_at\":\"2026-06-15T07:30:00Z\",$W1}]"
_eq "no session, 4.5h" "$(kinds)" "stalled:t-1"
_eq "--stalled-after" "$(kinds --stalled-after 5)" ""
jq -s . <(sess "$TMP/wt-t-1" idle) >"$TMP/sessions.json"; _eq "a live session" "$(kinds)" ""
echo '[]' >"$TMP/sessions.json"
tasks '[{"id":"t-1","state":{"state":"working","at":"2026-06-15T07:00:00Z"},"updated_at":"2026-06-15T08:00:00.123Z"}]'
_eq "exactly 4h is not, fractions parse" "$(kinds)" ""
tasks '[{"id":"t-1","state":{"state":"working","at":"2026-06-15T11:59:00Z"},"updated_at":"2026-06-01T08:00:00Z"}]'
_eq "a fresh declaration counts" "$(kinds)" ""
tasks '[{"id":"t-1","state":{"state":"working"},"updated_at":"whenever"}]'
_eq "no readable time is stalled" "$(kinds)" "stalled:t-1"
tasks '[{"id":"t-1","state":{"state":"paused","at":"2026-01-01T00:00:00Z"},"updated_at":"2026-01-01T00:00:00Z"}]'
_eq "paused never stalls" "$(kinds)" ""

echo "== unknown"
reset; tasks "[{\"id\":\"t-1\",\"status\":\"in_progress\",$W1}]"
_eq "in progress, undeclared" "$(kinds)" "unknown:t-1"
jq -s . <(sess "$TMP/wt-t-1" working) >"$TMP/sessions.json"; _eq "with a session is not" "$(kinds)" ""
echo '[]' >"$TMP/sessions.json"
tasks '[{"id":"t-1","status":"in_progress","labels":["ready-for-worktree-delete"]}]'; _eq "parked is not" "$(kinds)" ""
tasks '[{"id":"t-1","state":{"state":"unknown"}}]'; _eq "unreadable state" "$(kinds)" "unknown:t-1"
tasks '[{"id":"t-1","status":"unknown"}]'; _eq "unreadable status" "$(kinds)" "unknown:t-1"
rm "$TMP/sessions.json"; tasks '[{"id":"t-1","status":"in_progress"}]'
_eq "no session list: said, and judged as none live" "$(kinds)" "unreadable:- unknown:t-1"
RUN >/dev/null; _eq "and exits 2" "$?" 2

echo "== backlog"
reset; tasks '[{"id":"a","updated_at":"2026-01-01T00:00:00Z"},{"id":"c","updated_at":"2026-01-01T00:00:00Z","status":"blocked"}]'
_eq "an old open or blocked task is not judged" "$(kinds)" ""
BL=11; summary '["a","c"]'
_eq "the count from context.json: one line" "$(RUN)" "backlog - 11 open tasks not active, as of 1m ago"
_eq "--backlog count is the default" "$(RUN --backlog count)" "backlog - 11 open tasks not active, as of 1m ago"
_eq "each, the older spelling, is the count" "$(RUN --backlog each)" "backlog - 11 open tasks not active, as of 1m ago"
_eq "and so is summary" "$(RUN --backlog summary)" "backlog - 11 open tasks not active, as of 1m ago"
_eq "--backlog off" "$(RUN --backlog off; echo "exit $?")" "exit 0"
RUN --backlog sometimes >/dev/null 2>&1; _eq "anything else is usage" "$?" 1
RUN --stale-after 60 >/dev/null 2>&1; _eq "--stale-after is gone" "$?" 1
BL=1; summary '["a","c"]'; _eq "one" "$(RUN)" "backlog - 1 open task not active, as of 1m ago"
_eq "json" "$(RUN --format json | jq -c .)" '[{"kind":"backlog","id":"-","title":"","detail":"1 open task not active, as of 1m ago"}]'
BL=0; summary '["a","c"]'; _eq "none: nothing" "$(RUN)" ""
BL='"x"'; summary '["a","c"]'; OUT="$(RUN)"; RC=$?
_has "a malformed count: context.json is unreadable, said" "$RC:$OUT" "2:unreadable - a state file could not be read"
_hasnt "and no backlog line" "$OUT" "backlog"
BL=3; rm "$SC/context.json"; _eq "no context.json: unreadable once, no backlog line" "$(kinds)" "unreadable:-"
BL=0; summary '["a","c","h","i"]'
_eq "active in context.json without a record is unreadable" "$(kinds)" "unreadable:h unreadable:i"
echo '{"schema":2,' >"$SC/tasks/a.json"
_eq "a record that does not parse is named once" "$(kinds)" "unreadable:- unreadable:h unreadable:i"

echo "== whose tasks"
reset; tasks '[{"id":"a","assignee":"Sam","status":"in_progress"},{"id":"b","assignee":" pat ","status":"in_progress"},
  {"id":"c","status":"in_progress"},{"id":"d","assignee":"Sam","status":"in_progress","labels":["needs-decision"]}]'
_eq "whoami unknown: everyone's" "$(kinds)" "unknown:a unknown:b unknown:c unknown:d"
WHO='"Pat"'; summary '["a","b","c","d"]'; _eq "mine, unassigned, needs-decision" "$(kinds)" "unknown:b unknown:c unknown:d"
BL=5; summary '["a","b","c","d"]'; _has "the backlog count is the whole context's" "$(RUN)" "backlog - 5 open tasks not active"

echo "== the state directory"
reset; tasks '[{"id":"t-1","status":"in_progress"}]'; rm "$SC/context.json"
_eq "no summary yet: said, and the records still judged" "$(kinds)" "unreadable:- unknown:t-1"
_has "and why" "$(RUN)" "the context's task list has not been read into the state directory yet"
tasks '[{"id":"t-1","status":"in_progress"}]'
jq '.tracker = null' "$SC/tasks/t-1.json" >"$TMP/x" && mv "$TMP/x" "$SC/tasks/t-1.json"
_eq "a record with no tracker read is unreadable" "$(kinds)" "unreadable:t-1"
OUT="$(BATON_HOOK_BIN="$TMP/none" PATH="$(_path_without baton-hook)" HOME="$TMP/nohome" RUN)"; RC=$?
_has "no baton-hook binary: unreadable, not silence" "$RC:$OUT" "2:unreadable - baton's state directory could not be read"
_eq "and nothing else" "$(wc -l <<<"$OUT" | tr -d ' ')" 1

echo "== order, hostile text, read-only"
reset; BL=2; tasks '[{"id":"z","updated_at":"2026-01-01T00:00:00Z"},{"id":"y","status":"in_progress"},
  {"id":"x","state":{"state":"blocked","until":"2026-01-01"},"title":"a\nprompt evil \u001b[31m$(touch '"$TMP"'/pwned)"},
  {"id":"w","state":{"state":"working"},"updated_at":"2026-06-01T00:00:00Z"}]'
_eq "most pressing first" "$(kinds)" "overdue:x stalled:w unknown:y backlog:-"
OUT="$(RUN)"; _eq "a newline in a title adds no line" "$(wc -l <<<"$OUT" | tr -d ' ')" 4
_hasnt "no escape sequences" "$OUT" $'\033'
_eq "nothing executed" "$([ -e "$TMP/pwned" ] && echo yes || echo no)" no
_eq "no tracker or forge call, in any run so far" "$(cat "$DB/calls" 2>/dev/null)" ""
BEFORE="$(cd "$XDG_STATE_HOME" && find . -type f | sort | xargs cat | cksum)"; RUN >/dev/null
_eq "the state directory is not written" "$(cd "$XDG_STATE_HOME" && find . -type f | sort | xargs cat | cksum)" "$BEFORE"

echo "== cannot run"
reset
RUN --format xml >/dev/null 2>&1; _eq "bad format" "$?" 1
RUN --now yesterday >/dev/null 2>&1; _eq "bad --now" "$?" 1
"$S/sweep-check.sh" --context "$TMP/nope" >/dev/null 2>&1; _eq "no context" "$?" 1
jq 'del(.name)' "$CTXF" >"$TMP/noname.json"
"$S/sweep-check.sh" --context "$TMP/noname.json" >/dev/null 2>&1; _eq "a context without a name" "$?" 1
tasks '[]'; _eq "json with nothing" "$(RUN --format json)" "[]"
_eq "context on stdin" "$("$S/sweep-check.sh" --context - <"$CTXF"; echo $?)" 0

echo "== sessions.sh"
mkdir -p "$TMP/bin"; printf '#!/bin/sh\n[ "$*" = "agents --json" ] || exit 9\ncat "%s/agents"\n' "$TMP" >"$TMP/bin/claude"; chmod +x "$TMP/bin/claude"
export BATON_SESSIONS_TYPE=claude-code
L() { PATH="$TMP/bin:$PATH" "$S/sessions.sh" list 2>/dev/null; }
cat >"$TMP/agents" <<'EOF2'
[{"sessionId":"1","cwd":"/a","name":"n","status":"waiting","waitingFor":"permission prompt"},
 {"sessionId":"2","cwd":"/a","status":"busy"},{"sessionId":"3","cwd":"/a","status":"idle"},
 {"id":"4","cwd":"/a","state":"blocked"},{"sessionId":"5","cwd":"/a","status":"new-thing"},{"sessionId":"6"}]
EOF2
_eq "status mapping" "$(L | jq -r '[.[].status] | join(" ")')" "waiting working idle waiting unknown unknown"
_eq "waiting_for" "$(L | jq -r '.[0].waiting_for')" "permission prompt"
_eq "a missing cwd is empty" "$(L | jq -r '.[5].cwd')" ""
echo '[]' >"$TMP/agents"; _eq "none live" "$(L)" "[]"
echo 'Not logged in' >"$TMP/agents"; OUT="$(L)"; _eq "not JSON fails" "$?$OUT" 1
rm "$TMP/agents"; OUT="$(L)"; _eq "a failing claude fails" "$?$OUT" 1
reset; tasks "[{\"id\":\"t-1\",$W1}]"
printf '[{"sessionId":"1","cwd":"%s/sub"},{"sessionId":"2","cwd":"/a"},{"sessionId":"3","cwd":"%s"}]' "$TMP/wt-t-1" "$TMP/wt-t-1" >"$TMP/agents"
_eq "placed on the task whose worktree holds the cwd" "$(L | jq -r '[.[] | "\(.leaf):\(.context)"] | join(" ")')" "t-1:t null:null t-1:t"
_eq "without baton-hook: unplaced, still listed" \
  "$(BATON_HOOK_BIN="$TMP/none" PATH="$TMP/bin:$(_path_without baton-hook)" HOME="$TMP/nohome" "$S/sessions.sh" list | jq -c '[.[].leaf]')" "[null,null,null]"
BATON_SESSIONS_TYPE=nope "$S/sessions.sh" list >/dev/null 2>&1; _eq "no such backend" "$?" 4
BATON_SESSIONS_TYPE=../x "$S/sessions.sh" list >/dev/null 2>&1; _eq "bad backend name" "$?" 1

echo "== the sweep lists sessions through agent.sh"
# No override: the context's agent.type picks the sessions backend, via agent.sh sessions.
unset BATON_SESSIONS_TYPE
cp "$S/sessions/fake.sh" "$S/sessions/kiro.sh"
reset; tasks "[{\"id\":\"t-1\",$W1}]"
printf '[{"id":"k1","cwd":"%s","status":"waiting"}]' "$TMP/wt-t-1" >"$TMP/sessions.json"
jq '. + {agent: {type: "kiro"}}' "$CTXF" >"$TMP/ctx-kiro.json"
OUT="$("$S/sweep-check.sh" --context "$TMP/ctx-kiro.json" --now "$NOW" --today 2026-06-15 2>&1)"; RC=$?
_eq "agent.type kiro: its lease is read, and placed on the task by its worktree" "$RC:$OUT" "0:prompt t-1 session k1 is waiting at a prompt — Title t-1"
rm "$TMP/sessions.json"
OUT="$("$S/sweep-check.sh" --context "$TMP/ctx-kiro.json" --now "$NOW" --today 2026-06-15 2>&1)"; RC=$?
_eq "agent.type kiro: leases unreadable, the state directory alone answers" "$RC:$OUT" "0:"
OUT="$(BATON_HOOK_BIN="$TMP/none" PATH="$(_path_without baton-hook)" HOME="$TMP/nohome" \
  "$S/sweep-check.sh" --context "$TMP/ctx-kiro.json" --now "$NOW" --today 2026-06-15 2>&1)"; RC=$?
_has "agent.type kiro: neither source, nothing judged" "$RC:$OUT" "2:unreadable - "
# The override still wins over agent.type.
echo '[]' >"$TMP/sessions.json"; rm "$S/sessions/kiro.sh"
OUT="$(BATON_SESSIONS_TYPE=fake "$S/sweep-check.sh" --context "$TMP/ctx-kiro.json" --now "$NOW" --today 2026-06-15 2>&1)"; RC=$?
_eq "BATON_SESSIONS_TYPE overrides agent.type" "$RC:$OUT" "0:"

echo "== the sweep reads baton's state directory (claude-code, the real binary)"
# The default backend: sessions come from the session files baton's hooks write, read through
# hooks/run and baton-hook.
# state_sess <id> <cwd> <status> [pid]: a session file as state.md defines it.
state_sess() { jq -n --arg id "$1" --arg c "$2" --arg s "$3" --argjson pid "${4:-null}" \
  '{schema:2, session_id:$id, agent:"claude-code", role:"worker", leaf:null, context:"t", pid:$pid,
    launch_dir:$c, cwd:$c, branch:null, tmux:{session:"tm-1",window:"0",pane:"0",pane_id:"%1"},
    status:$s, waiting:(if $s == "needs_permission" then {kind:"permission", text:"Bash: make", since:"2026-06-15T11:00:00Z"} else null end),
    last_prompt:null, last_message:null, last_tool:null, tool_calls:0,
    started_at:"2026-06-15T10:00:00Z", idle_since:null, ended_at:null, updated_at:"2026-06-15T11:00:00Z"}' >"$SD/$1.json"; }
reset; tasks "[{\"id\":\"t-1\",\"updated_at\":\"2026-06-01T11:00:00Z\",\"state\":{\"state\":\"working\",\"at\":\"2026-06-01T11:00:00Z\"},$W1}]"
SD="$SC/sessions"
CC() { "$S/sweep-check.sh" --context "$CTXF" --now "$NOW" --today 2026-06-15 2>&1; }
state_sess s1 "$TMP/wt-t-1" needs_permission
_eq "a session waiting on a permission is a prompt" "$(CC)" "prompt t-1 session tm-1 is waiting at a prompt (permission: Bash: make) — Title t-1"
state_sess s1 "$TMP/wt-t-1" working
_eq "a working session keeps the task from stalling" "$(CC)" ""
state_sess s1 "$TMP/wt-t-1" ended
_has "an ended session is not live: stalled" "$(CC)" "stalled t-1"
bash -c 'exit 0' & DEADPID=$!; wait "$DEADPID"
state_sess s1 "$TMP/wt-t-1" idle "$DEADPID"
_has "a dead session (pid gone) is not live: stalled" "$(CC)" "stalled t-1"
state_sess s1 /elsewhere needs_permission; jq '.leaf = "t-1"' "$SD/s1.json" >"$TMP/x" && mv "$TMP/x" "$SD/s1.json"
_has "the session file's own leaf places it, whatever its cwd" "$(CC)" "prompt t-1 session tm-1"
unset XDG_STATE_HOME
echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
