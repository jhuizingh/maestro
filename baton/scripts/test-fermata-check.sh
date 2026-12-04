#!/usr/bin/env bash
# baton — tests for fermata-check.sh, baton:doctor's check of an installed fermata binary: silent
# when fermata is absent, a warning (never a failure) below 0.4.0, ok from 0.4.0. Hermetic: fermata
# is a stub. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
FC="$HERE/fermata-check.sh"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP" CLAUDE_CONFIG_DIR="$TMP/claude" BATON_HOOK_REPO=https://example.com/r
unset FERMATA_BIN

PASS=0; FAIL=0
_ok()  { PASS=$((PASS+1)); printf '  ✅ %s\n' "$1"; }
_bad() { FAIL=$((FAIL+1)); printf '  ❌ %s\n     %s\n' "$1" "$2"; }
_eq()  { if [ "$2" = "$3" ]; then _ok "$1"; else _bad "$1" "got '$2', want '$3'"; fi; }
_stub() { mkdir -p "$TMP/$1"; printf '#!/bin/sh\n%s\n' "$2" >"$TMP/$1/fermata"; chmod +x "$TMP/$1/fermata"; }

echo "fermata-check.sh"
_eq "no fermata: nothing to say" "$(PATH=/usr/bin:/bin "$FC")" '{"checks":[]}'
_stub old  'echo "fermata 0.2.0 (ed4c508cbb02, built 2026-11-29 20:50 UTC)"'
_stub min  'echo "fermata 0.4.0 (abc)"'
_stub new  'echo "fermata 0.10.1"'
_stub none 'exit 2'
_eq "0.2.0: warn, with the reinstall" "$(PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -c '.checks[] | [.status, .fix]')" \
    '["warn","cargo install --locked --force --git https://example.com/r fermata"]'
_eq "0.4.0: ok" "$(PATH="$TMP/min:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "0.10.1: ok (numeric, not lexical)" "$(PATH="$TMP/new:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "no version (pre-0.2): warn" "$(PATH="$TMP/none:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" warn
_eq "FERMATA_BIN is used first" "$(FERMATA_BIN="$TMP/min/fermata" PATH="$TMP/old:/usr/bin:/bin" "$FC" | jq -r '.checks[].status')" ok
_eq "never a fail" "$(for d in old min new none; do PATH="$TMP/$d:/usr/bin:/bin" "$FC"; done | jq -s -c '[.[].checks[].status] | index("fail")')" null

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
