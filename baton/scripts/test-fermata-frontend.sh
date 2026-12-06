#!/usr/bin/env bash
# A frontend reads the state files and calls frontend.sh, nothing else (references/frontend.md).
# Fails when fermata's Rust source runs a tracker or forge tool, or any baton script other than
# frontend.sh: tracker.sh, forge.sh, pr-review.sh, resolve-context.sh and the rest are baton's.
# Strings that only name a script (fermata recognises `tracker.sh` in a transcript) are fine:
# the lint looks for a program being run, or a script path being built.
#
#   bash baton/scripts/test-fermata-frontend.sh [--self-test]
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SRC="$ROOT/fermata/src"
PASS=0
FAIL=0
_ok() { PASS=$((PASS + 1)); echo "  ok   $1"; }
_bad() { FAIL=$((FAIL + 1)); echo "  FAIL $1${2:+ — $2}"; }

# A program run by name: the tracker's and the forge's tools, or a baton script.
RUN='(run_cmd|Command::new)\([[:space:]]*"(bd|gh|dolt|git-bug|jira|glab|[^"]*\.sh)"'
# A baton script path built for running: anything under scripts/ but frontend.sh. (A user's
# own adapter script, `<workspace>/…sh`, is not baton's.)
PATHS='join\([[:space:]]*"scripts/[^"]+\.sh"\)|join\([[:space:]]*"scripts"\)\.join\([[:space:]]*"[^"]+\.sh"\)'
ALLOWED='join\([[:space:]]*"scripts/frontend\.sh"\)|join\([[:space:]]*"scripts"\)\.join\([[:space:]]*"frontend\.sh"\)'

hits() { # <file|dir>: offending lines, comments dropped
  grep -rnHE "$RUN|$PATHS" "$1" --include='*.rs' 2>/dev/null \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' \
    | grep -vE "$ALLOWED" || true
}

echo "== the patterns =="
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
cat >"$T/caught.rs" <<'EOF'
run_cmd("bd", &a, None);
Command::new("gh");
let x = run_cmd("bash", &[b.join("scripts/tracker.sh")]);
let t = baton.join("scripts/forge.sh");
let p = baton.join("scripts").join("pr-review.sh");
EOF
cat >"$T/fine.rs" <<'EOF'
let f = baton.join("scripts/frontend.sh");
let ok = p.join("scripts").is_dir();
let user = workspace.join("info.sh");
if w == "tracker.sh" || w.ends_with("/tracker.sh") {}
// Command::new("gh") in a comment
run_cmd("tmux", &a, None);
EOF
n="$(hits "$T/caught.rs" | wc -l | tr -d ' ')"
[ "$n" = 5 ] && _ok "catches every call" || _bad "catches every call" "caught $n of 5"
[ -z "$(hits "$T/fine.rs")" ] && _ok "lets frontend.sh, names and comments through" \
  || _bad "lets frontend.sh, names and comments through" "$(hits "$T/fine.rs")"
[ "${1:-}" = --self-test ] && { echo; echo "passed: $PASS  failed: $FAIL"; [ "$FAIL" -eq 0 ]; exit; }

echo "== fermata/src =="
if [ ! -d "$SRC" ]; then
  _bad "fermata/src exists"
else
  h="$(hits "$SRC")"
  if [ -z "$h" ]; then
    _ok "fermata runs no tracker, forge or baton script but frontend.sh"
  else
    while IFS= read -r l; do
      _bad "${l#"$ROOT"/}" "read the state files, or call scripts/frontend.sh"
    done <<<"$h"
  fi
  # The modules that read the tracker and the forge are gone for good.
  for m in forge pr review signature worktrees; do
    [ -e "$SRC/$m.rs" ] && _bad "fermata/src/$m.rs is gone" || _ok "fermata/src/$m.rs is gone"
  done
fi

echo
echo "passed: $PASS  failed: $FAIL"
[ "$FAIL" -eq 0 ]
