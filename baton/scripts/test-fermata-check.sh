#!/usr/bin/env bash
# baton — tests for fermata-check.sh, baton:doctor's check of an installed fermata binary: silent
# when fermata is absent, a warning (never a failure) below 0.5.0 or behind the fermata version at the
# plugin's installed commit, ok from there, and a reinstall pinned to that commit (main HEAD, said
# in `pin`, when none is recorded). Also hook-binary.sh drift: one combined rebuild for whichever of
# baton-hook and fermata are behind.
# Hermetic: fermata is a stub. Exit 0 = all passed.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
FC="$HERE/fermata-check.sh"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP" CLAUDE_CONFIG_DIR="$TMP/claude" BATON_HOOK_REPO=https://example.com/r
unset FERMATA_BIN BATON_HOOK_REV BATON_HOOK_BIN BATON_PIN_SRC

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

# Behind the plugin: the marketplace clone holds fermata's Cargo.toml at the installed commit.
echo "fermata-check.sh: behind the plugin's installed commit"
CLONE="$TMP/clone"; mkdir -p "$CLONE/fermata"
printf '[package]\nname = "fermata"\nversion = "0.10.0"\n\n[dependencies]\nversion = "9.9.9"\n' >"$CLONE/fermata/Cargo.toml"
git -C "$CLONE" init -q && git -C "$CLONE" add -A \
  && git -C "$CLONE" -c user.name=t -c user.email=t@t commit -qm pin
PINSHA="$(git -C "$CLONE" rev-parse HEAD)"
_record() { # $1 = sha the plugin was installed from
  jq -n --arg p "$HERE/.." --arg s "$1" '{plugins:{"baton@maestro":[{scope:"user",installPath:$p,gitCommitSha:$s}]}}' \
    >"$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
}
jq -n --arg l "$CLONE" '{maestro:{source:{source:"github",repo:"o/r"},installLocation:$l}}' \
  >"$CLAUDE_CONFIG_DIR/plugins/known_marketplaces.json"
_record "$PINSHA"
_stub behind 'echo "fermata 0.6.1 (abc)"'
_stub equal  'echo "fermata 0.10.0 (abc)"'
_stub newer  'echo "fermata 0.11.0 (abc)"'
_fc() { PATH="$TMP/$1:/usr/bin:/bin" "$FC" | jq -c ".checks[] | $2"; }
_eq "pinned-version reads [package] version at the commit" "$("$HERE/hook-binary.sh" pinned-version fermata)" 0.10.0
_eq "behind (0.6.1 < 0.10.0): warn, behind, pinned fix" "$(_fc behind '[.status, .behind, .want, .fix]')" \
    "[\"warn\",true,\"0.10.0\",\"cargo install --locked --force --git https://example.com/r --rev $PINSHA fermata\"]"
_eq "behind: the detail names both versions" "$(_fc behind '.detail | test("0[.]6[.]1.*0[.]10[.]0")')" true
_eq "equal: ok" "$(_fc equal '[.status, .behind]')" '["ok",false]'
_eq "newer than the pin: ok (no downgrade)" "$(_fc newer '[.status, .behind]')" '["ok",false]'
_eq "unknown version: warn, behind" "$(_fc none '[.status, .behind, .version]')" '["warn",true,""]'
_eq "below 0.5.0 keeps the schema warning" "$(_fc old '.detail | test("older than 0[.]5[.]0")')" true
_record fedcba9876543210fedcba9876543210fedcba98
_eq "pin not in the clone: version unknown, only the floor applies" "$(_fc behind '[.status, .want]')" '["ok",""]'
rm "$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
_eq "no pin recorded: only the floor applies" "$(_fc behind '[.status, .want]')" '["ok",""]'

echo "hook-binary.sh drift"
HB="$HERE/hook-binary.sh"; PV="$(jq -r .version "$HERE/../.claude-plugin/plugin.json")"
mkdir -p "$TMP/hb"
_hb() { printf '#!/bin/sh\necho "baton-hook %s"\n' "$2" >"$TMP/hb/$1"; chmod +x "$TMP/hb/$1"; }
_hb same "$PV"; _hb old 0.1.0; _hb newer "${PV%%.*}.999.0"
_drift() { BATON_HOOK_BIN="$TMP/hb/$1" PATH="$TMP/$2:/usr/bin:/bin" "$HB" drift | jq -c "$3"; }
_record "$PINSHA"
_eq "both behind: one command rebuilds both at the pin" "$(_drift old behind '[[.behind[].crate], .command]')" \
    "[[\"baton-hook\",\"fermata\"],\"cargo install --locked --force --git https://example.com/r --rev $PINSHA baton-hook fermata\"]"
_eq "both behind: the line names have → want" "$(_drift old behind .line)" "\"baton-hook 0.1.0 → $PV, fermata 0.6.1 → 0.10.0\""
_eq "only fermata behind" "$(_drift same behind .command)" \
    "\"cargo install --locked --force --git https://example.com/r --rev $PINSHA fermata\""
_eq "only baton-hook behind" "$(_drift old equal .command)" \
    "\"cargo install --locked --force --git https://example.com/r --rev $PINSHA baton-hook\""
_eq "both current: nothing to do" "$(_drift same equal '[.behind, .command]')" '[[],""]'
_eq "newer baton-hook (same major) and fermata: not behind" "$(_drift newer newer '[.behind, .command]')" '[[],""]'
_eq "no fermata: silent about it" "$(BATON_HOOK_BIN="$TMP/hb/same" PATH=/usr/bin:/bin "$HB" drift | jq -c .behind)" '[]'
_eq "missing baton-hook: behind" "$(_drift nope equal '[.behind[] | [.crate, .have]]')" '[["baton-hook",""]]'
_eq "unknown baton-hook version: behind" \
    "$(printf '#!/bin/sh\nexit 2\n' >"$TMP/hb/mute"; chmod +x "$TMP/hb/mute"; _drift mute equal '[.behind[].crate]')" '["baton-hook"]'
rm "$CLAUDE_CONFIG_DIR/plugins/installed_plugins.json"
_eq "no pin recorded: baton-hook still compared to the plugin, fermata only to the floor" \
    "$(_drift old behind '[[.behind[].crate], (.command | test("--rev")), (.pin | test("main HEAD"))]')" '[["baton-hook"],false,true]'

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
