#!/usr/bin/env bash
# baton — is an installed fermata binary new enough for baton's state directory? (baton:doctor)
#
#   fermata-check.sh     JSON: {checks: [{name, status, detail, version, want, behind, fix?, pin?}]},
#                        the shape of agent.sh health (pin: where fix's install pins to, as
#                        hook-binary.sh check reports it; want: fermata's version at that pin, "" when
#                        unknown; behind: whether a rebuild at the pin is due, for hook-binary.sh drift)
#
# fermata is optional: with no `fermata` on PATH (or $FERMATA_BIN) the list is empty and doctor
# says nothing. From 0.5.0 fermata reads schema 2 of baton's state directory (references/state.md).
# 0.4.x reads schema 1, which nothing writes any more, and skips every newer file; older still reads
# the retired fermata plugin's session records. Either way it shows no sessions. That is a warning,
# never a failure: baton works without fermata.
#
# Behind the plugin is a warning too: fermata's version at the commit this plugin was installed from
# (hook-binary.sh pinned-version) is what a rebuild at the pin gives, so an older binary is missing
# whatever landed since. With no pin recorded, or a clone that cannot say, only the 0.5.0 floor is
# checked. A newer binary than the pin is ok: rebuilding would downgrade it.
#
# The retired fermata *plugin* is the agent's business (agent.sh health, for claude-code).

set -uo pipefail

HERE="$(cd -P "$(dirname "$0")" && pwd)"
MIN=0.5.0

BIN="${FERMATA_BIN:-$(command -v fermata 2>/dev/null)}"
[ -n "$BIN" ] && [ -x "$BIN" ] || { jq -cn '{checks: []}'; exit 0; }

HAVE="$("$BIN" --version 2>/dev/null | awk 'NR==1 {print $2}')"
# The reinstall is pinned to the commit this plugin was installed from, exactly as baton-hook's is
# (hook-binary.sh): without --rev cargo builds main HEAD, which can be newer than the plugin.
FIX="$("$HERE/hook-binary.sh" install-cmd fermata)"
PIN="$("$HERE/hook-binary.sh" pin)"
WANT="$("$HERE/hook-binary.sh" pinned-version fermata 2>/dev/null)"
case "$WANT" in [0-9]*.*) ;; *) WANT="" ;; esac

# 0 when $1 >= $2 (numeric dotted versions; anything after a '-' is ignored).
_ge() {
  awk -v a="${1%%-*}" -v b="${2%%-*}" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, "."); k = (n > m ? n : m)
    for (i = 1; i <= k; i++) { if ((x[i] + 0) > (y[i] + 0)) exit 0; if ((x[i] + 0) < (y[i] + 0)) exit 1 }
    exit 0 }'
}

STATUS=warn
case "$HAVE" in
  [0-9]*.*)
    if ! _ge "$HAVE" "$MIN"; then
      DETAIL="fermata $HAVE → $BIN is older than $MIN: it cannot read this baton's state directory (schema 2), so it shows no sessions"
    elif [ -n "$WANT" ] && ! _ge "$HAVE" "$WANT"; then
      DETAIL="fermata $HAVE → $BIN is behind this plugin, whose installed commit has fermata $WANT: rebuild at that commit"
    else
      STATUS=ok; DETAIL="fermata $HAVE → $BIN"
    fi ;;
  *) HAVE=""; DETAIL="$BIN does not report a version (older than $MIN?)" ;;
esac

if [ "$STATUS" = ok ]; then
  jq -cn --arg d "$DETAIL" --arg v "$HAVE" --arg w "$WANT" \
    '{checks: [{name: "fermata", status: "ok", detail: $d, version: $v, want: $w, behind: false}]}'
else
  jq -cn --arg d "$DETAIL" --arg v "$HAVE" --arg w "$WANT" --arg f "$FIX" --arg p "$PIN" \
    '{checks: [{name: "fermata", status: "warn", detail: $d, version: $v, want: $w, behind: true, fix: $f, pin: $p}]}'
fi
