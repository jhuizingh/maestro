#!/usr/bin/env bash
# baton — tests for fermata-check.sh, baton:doctor's check of an installed fermata binary: silent
# when fermata is absent, a warning (never a failure) below 0.5.0, ok from 0.5.0, and a reinstall
# pinned to the plugin's installed commit (main HEAD, said in `pin`, when none is recorded).
# Hermetic: fermata is a stub. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
FC="$HERE/fermata-check.sh"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP" CLAUDE_CONFIG_DIR="$TMP/claude" BATON_HOOK_REPO=https://example.com/r
unset FERMATA_BIN BATON_HOOK_REV

PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_stub() { mkdir -p "$TMP/$1"; printf '#!/bin/sh\n%s\n' "$2" >"$TMP/$1/fermata"; chmod +x "$TMP/$1/fermata"; }

echo "fermata-check.sh"
_eq "no fermata: nothing to say" "$(PATH=/usr/bin:/bin "$FC")" '{"checks":[]}'
_stub old  'echo "fermata 0.2.0 (ed4c508cbb02, built 2026-11-29 20:50 UTC)"'
_stub min  'echo "fermata 0.5.0 (abc)"'
_stub v4   'echo "fermata 0.4.1 (abc)"'
_stub new  'echo "fermata 0.10.1"'
_stub none 'exit 2'
_eq "0.2.0: warn, with the reinstall" "$(PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -c '.checks[] | [.status, .fix]')" \
    '["warn","cargo install --locked --force --git https://example.com/r fermata"]'
_eq "no install record: the pin says it builds main HEAD" \
    "$(PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -r '.checks[].pin | test("main HEAD")')" true

# The install record names this plugin's commit: the reinstall is pinned to it, as baton-hook's is.
SHA=0123456789abcdef0123456789abcdef01234567
mkdir -p "$CLAUDE_CONFIG_DIR/plugins"
jq -n --arg p "$HERE/.." --arg s "$SHA" '{plugins:{"baton@maestro":[{scope:"user",installPath:$p,gitCommitSha:$s}]}}' \
  >"$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
_eq "installed commit recorded: the fix pins --rev to it" \
    "$(PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -c '.checks[] | [.fix, (.pin | contains($s))]' --arg s "$SHA")" \
    "[\"cargo install --locked --force --git https://example.com/r --rev $SHA fermata\",true]"
_eq "no version: the fix is pinned too" \
    "$(PATH="$TMP/none:/usr/bin:/bin" "$FC" | jq -r '.checks[].fix')" \
    "cargo install --locked --force --git https://example.com/r --rev $SHA fermata"
_eq "a non-hex BATON_HOOK_REV is never put in the command" \
    "$(BATON_HOOK_REV='abc1234;touch x' PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -r '.checks[].fix')" \
    "cargo install --locked --force --git https://example.com/r fermata"
rm "$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
_eq "0.5.0: ok" "$(PATH="$TMP/min:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "0.4.1 (reads schema 1): warn" "$(PATH="$TMP/v4:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" warn
_eq "0.10.1: ok (numeric, not lexical)" "$(PATH="$TMP/new:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "no version (pre-0.2): warn" "$(PATH="$TMP/none:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" warn
_eq "FERMATA_BIN is used first" "$(FERMATA_BIN="$TMP/min/fermata" PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "never a fail" "$(for d in old min new none; do PATH="$TMP/$d:/usr/bin:/bin" "$FC"; done | jq -s -c '[.[].checks[].status] | index("fail")')" null

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
