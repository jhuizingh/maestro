#!/usr/bin/env bash
# baton — the compatibility rendering of the workflow state model: ONE token for one task.
#
# Superseded by scripts/workflow-state.sh (phase, ball and flags; references/workflow-state.md),
# which derives this token too, as `compat`. This shim keeps the old interface for callers that
# have not moved: it turns its flags into the model's inputs object, runs the derivation, and
# prints the old fields (plus `workflow`, the phase, ball and flags it came with).
#
# THE VOCABULARY — exactly one of these comes out, and the set is closed:
#
#   unstarted                 nothing has been done on this branch yet
#   blocked                   an open blocker bead stands in the way
#   in-progress               commits (or uncommitted changes) exist, no PR yet
#   waiting-on-ci             a PR is open and its checks are still running
#   waiting-on-human          a PR is open and needs a person — to review a green one, to look
#                             at a red one, or to decide about one closed without merging
#   merged-needs-finish       the branch landed but `baton:finish` never ran
#   done-awaiting-delete      finished and flagged; a later cleanup pass removes the worktree
#   done-followups-elsewhere  finished, with follow-up work living on another bead/worktree
#   reviewing                 a review task (--kind review) whose review is still open
#   unknown                   the signals available could not decide
#
# The ladder that produces it, and its mapping to phase and ball, are in
# references/workflow-state.md ("The compatibility rendering").
#
# Usage:
#   task-state.sh [--verdict <v>] [--verdict-reason <text>] [--labels <text>] [--status <s>]
#                 [--merged <yes|no|unknown>] [--has-work <yes|no|unknown>]
#                 [--dirty <yes|no|unknown>] [--pr-state <s>] [--pr-number <n>]
#                 [--failing <text>] [--pending <text>]
#                 [--blockers <text>] [--unblocks <text>]
#                 [--kind task|review] [--review-state <s>] [--unpushed <yes|no|unknown>]
#                 [--format json|env]
#
# INPUTS:
#   --verdict         cleanup-verdict.sh's `verdict` field; default `unknown`
#   --verdict-reason  its `reason` field
#   --labels          the leaf's readiness labels, whitespace-separated (bd's bullet formatting is
#                     tolerated: tokens are matched whole)
#   --status          the leaf bead's status (open, in_progress, closed, …, or unknown)
#   --merged          from scripts/merge-state.sh
#   --has-work        from scripts/merge-state.sh — commits the base does not already have
#   --dirty           `git status --porcelain` non-empty = yes
#   --pr-state        MERGED | OPEN | CLOSED | "" (from merge-state.sh)
#   --pr-number       for the reason lines
#   --failing         failing check-run names, whitespace-separated
#   --pending         pending check-run names, whitespace-separated
#   --blockers        ids of OPEN beads blocking this one (the caller filters by status)
#   --unblocks        ids of OPEN beads this one blocks
#   --kind            task (default) | review
#   --review-state    review only: our effective review (scripts/review-state.sh)
#   --unpushed        commits of ours that exist only in this worktree
#
# JSON fields / env vars:
#   state        STATE          one token from the vocabulary above
#   label        STATE_LABEL    the same thing as a human phrase ("waiting on the human")
#   reason       STATE_REASON   one line naming the signals that decided it
#   next         STATE_NEXT     the suggested next action, or ""
#   notes        STATE_NOTES    newline-separated secondary observations
#   workflow     WORKFLOW_*     phase, ball, who, until, flags (as workflow-state.sh)
#
# Exit status: 0 whenever a state was reached, INCLUDING `unknown`. Non-zero only for a usage
# error. Without a baton-hook that can derive, the answer is `unknown` and says why.
#
# Requires: bash, jq, the baton-hook binary.

set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
FORMAT=json
VERDICT=unknown; VERDICT_REASON=""; LABELS=""; BEAD_STATUS=unknown
MERGED=unknown; HAS_WORK=unknown; DIRTY=unknown
PR_STATE=""; PR_NUMBER=""; FAILING=""; PENDING=""; BLOCKERS=""; UNBLOCKS=""
KIND=task; REVIEW_STATE=""; UNPUSHED=unknown

_die() { echo "task-state: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --verdict)        VERDICT="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --verdict-reason) VERDICT_REASON="${2:-}"; shift 2 || _die "option '$1' needs a value" ;;
    --labels)         LABELS="${2:-}";         shift 2 || _die "option '$1' needs a value" ;;
    --status)         BEAD_STATUS="${2:-}";    shift 2 || _die "option '$1' needs a value" ;;
    --merged)         MERGED="${2:-}";         shift 2 || _die "option '$1' needs a value" ;;
    --has-work)       HAS_WORK="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --dirty)          DIRTY="${2:-}";          shift 2 || _die "option '$1' needs a value" ;;
    --pr-state)       PR_STATE="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --pr-number)      PR_NUMBER="${2:-}";      shift 2 || _die "option '$1' needs a value" ;;
    --failing)        FAILING="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --pending)        PENDING="${2:-}";        shift 2 || _die "option '$1' needs a value" ;;
    --blockers)       BLOCKERS="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --unblocks)       UNBLOCKS="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --kind)           KIND="${2:-}";           shift 2 || _die "option '$1' needs a value" ;;
    --review-state)   REVIEW_STATE="${2:-}";   shift 2 || _die "option '$1' needs a value" ;;
    --unpushed)       UNPUSHED="${2:-}";       shift 2 || _die "option '$1' needs a value" ;;
    --format)         FORMAT="${2:-json}";     shift 2 || _die "option '$1' needs a value" ;;
    -h|--help)        sed -n '2,68p' "$0"; exit 0 ;;
    *) _die "unknown argument '$1'" ;;
  esac
done

case "$FORMAT" in json|env) ;; *) _die "unknown --format '$FORMAT' (want json or env)" ;; esac

# An empty value is a signal the caller failed to compute, which is what `unknown` means.
[ -n "$VERDICT" ]     || VERDICT=unknown
[ -n "$BEAD_STATUS" ] || BEAD_STATUS=unknown
[ -n "$MERGED" ]      || MERGED=unknown
[ -n "$HAS_WORK" ]    || HAS_WORK=unknown
[ -n "$DIRTY" ]       || DIRTY=unknown
[ -n "$KIND" ]        || KIND=task
[ -n "$UNPUSHED" ]    || UNPUSHED=unknown
case "$KIND" in task|review) ;; *) _die "--kind must be task or review (got '$KIND')" ;; esac

for v in MERGED HAS_WORK DIRTY UNPUSHED; do
  case "${!v}" in yes|no|unknown) ;;
    *) _die "--$(echo "$v" | tr 'A-Z_' 'a-z-') must be yes, no or unknown (got '${!v}')" ;;
  esac
done
case "$VERDICT" in
  confirmed-ready|looks-done-unlabeled|label-state-mismatch|not-ready|unknown) ;;
  *) _die "--verdict must be a cleanup-verdict.sh verdict or unknown (got '$VERDICT')" ;;
esac
case "$PR_STATE" in
  MERGED|OPEN|CLOSED|"") ;;
  *) _die "--pr-state must be MERGED, OPEN, CLOSED or empty (got '$PR_STATE')" ;;
esac
case "$PR_NUMBER" in ''|*[!0-9]*) PR_NUMBER="" ;; esac

# --- the model's inputs ------------------------------------------------------------------------
# A worktree exists (this is asked about one), so `git.branch` is yes.
INPUTS="$(jq -n \
  --arg kind "$KIND" --arg verdict "$VERDICT" --arg vreason "$VERDICT_REASON" \
  --arg labels "$LABELS" --arg status "$BEAD_STATUS" \
  --arg merged "$MERGED" --arg has_work "$HAS_WORK" --arg dirty "$DIRTY" --arg unpushed "$UNPUSHED" \
  --arg pr_state "$PR_STATE" --arg pr_number "$PR_NUMBER" \
  --arg failing "$FAILING" --arg pending "$PENDING" \
  --arg blockers "$BLOCKERS" --arg unblocks "$UNBLOCKS" --arg review "$REVIEW_STATE" '
  def words: [splits("[[:space:]]+") | select(. != "")];
  {
    kind: $kind,
    verdict: {verdict: $verdict, reason: $vreason},
    tracker: {status: $status, labels: ($labels | words),
              blockers: ($blockers | words), unblocks: ($unblocks | words)},
    git: {branch: "yes", merged: $merged, has_work: $has_work, dirty: $dirty, unpushed: $unpushed},
    change: (if $pr_state == "" and $pr_number == "" then null else
              {state: ($pr_state | ascii_downcase),
               number: (if $pr_number == "" then null else ($pr_number | tonumber) end),
               checks: {failing: ($failing | words), pending: ($pending | words)}} end),
    review: {state: $review}
  }')" || _die "could not build the inputs"

if ! OUT="$("$HERE/workflow-state.sh" <<<"$INPUTS" 2>/dev/null)"; then
  OUT="$(jq -n '{phase: null, ball: "unknown", who: [], until: null, flags: [],
    compat: {state: "unknown", label: "unknown"},
    reason: "the workflow derivation is unavailable: the baton-hook binary is missing or older than the plugin",
    next: "run baton:doctor to install or update baton-hook, then re-run", notes: []}')"
fi

case "$FORMAT" in
  json)
    jq '{state: .compat.state, label: .compat.label, reason, next, notes,
         workflow: {phase, ball, who, until, flags}}' <<<"$OUT"
    ;;
  env)
    jq -r '
      def q: tostring | @sh;
      "export STATE=\(.compat.state | q)",
      "export STATE_LABEL=\(.compat.label | q)",
      "export STATE_REASON=\(.reason | q)",
      "export STATE_NEXT=\(.next | q)",
      "export STATE_NOTES=\(.notes | join("\n") | q)",
      "export WORKFLOW_PHASE=\(.phase // "" | q)",
      "export WORKFLOW_BALL=\(.ball | q)",
      "export WORKFLOW_FLAGS=\(.flags | join(" ") | q)"
    ' <<<"$OUT"
    ;;
esac
