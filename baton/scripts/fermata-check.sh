#!/usr/bin/env bash
# baton — is an installed fermata binary new enough for baton's state directory? (baton:doctor)
#
#   fermata-check.sh     JSON: {checks: [{name, status, detail, fix?}]}, the shape of agent.sh health
#
# fermata is optional: with no `fermata` on PATH (or $FERMATA_BIN) the list is empty and doctor
# says nothing. From 0.4.0 fermata reads its sessions from baton's state directory; an older one
# still reads the retired fermata plugin's session records, which nothing writes any more, so it
# shows no sessions. That is a warning, never a failure: baton works without fermata.
#
# The retired fermata *plugin* is the agent's business (agent.sh health, for claude-code).

set -uo pipefail

HERE="$(cd -P "$(dirname "$0")" && pwd)"
MIN=0.4.0

BIN="${FERMATA_BIN:-$(command -v fermata 2>/dev/null)}"
[ -n "$BIN" ] && [ -x "$BIN" ] || { jq -cn '{checks: []}'; exit 0; }

HAVE="$("$BIN" --version 2>/dev/null | awk 'NR==1 {print $2}')"
FIX="cargo install --locked --force --git $("$HERE/hook-binary.sh" repo) fermata"

# 0 when $1 >= $2 (numeric dotted versions; anything after a '-' is ignored).
_ge() {
  awk -v a="${1%%-*}" -v b="${2%%-*}" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, "."); k = (n > m ? n : m)
    for (i = 1; i <= k; i++) { if ((x[i] + 0) > (y[i] + 0)) exit 0; if ((x[i] + 0) < (y[i] + 0)) exit 1 }
    exit 0 }'
}

case "$HAVE" in
  [0-9]*.*)
    if _ge "$HAVE" "$MIN"; then
      jq -cn --arg d "fermata $HAVE → $BIN" '{checks: [{name: "fermata", status: "ok", detail: $d}]}'
    else
      jq -cn --arg d "fermata $HAVE → $BIN is older than $MIN: it reads the retired plugin's session records, so it shows no sessions" \
        --arg f "$FIX" '{checks: [{name: "fermata", status: "warn", detail: $d, fix: $f}]}'
    fi ;;
  *)
    jq -cn --arg d "$BIN does not report a version (older than $MIN?)" --arg f "$FIX" \
      '{checks: [{name: "fermata", status: "warn", detail: $d, fix: $f}]}' ;;
esac
