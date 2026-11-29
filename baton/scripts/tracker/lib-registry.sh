#!/usr/bin/env bash
# baton — the branch registry, for any backend whose substrate is an append-only comment stream.
#
# Sourced by a tracker backend; not executable on its own. beads, jira and github-issues all store
# registry entries as comments, so the envelope and the fold live here once rather than three
# times. See references/tracker.md for the interface this implements.
#
# THE MODEL: AN APPEND-ONLY LOG, FOLDED ON READ.
#
# record-branch, update-branch and rename-branch all APPEND an entry. Nothing is ever edited or
# deleted.
# list-branches reads the whole log and folds it: entries group by repo+branch, and within a
# group later entries overlay earlier ones KEY BY KEY, so a partial update ({"status":"merged"})
# changes only what it names and leaves the worktree path and creation time alone.
#
# That is forced by the substrate, not chosen for elegance: comment streams are append-only in
# practice everywhere (editing a comment is either unavailable or a permission a workflow tool
# should not need). Designing the fold into the interface means no backend has to fake mutation.
#
# It also buys the thing this whole feature was filed for. The log IS the provenance record: a
# bead that had three branches over its life leaves three groups, each with its own history, and
# an interrupted session can only ever leave a stale entry — never a half-written one.
#
# THE ENVELOPE. One JSON object per comment, on a single line:
#
#     {"baton":"branch","v":1,"repo":"…","branch":"…","worktree":"…","created":"…","status":"open"}
#
# `"baton":"branch"` is the discriminator. A comment that is not JSON, or is JSON without that
# key, is somebody's prose and is SKIPPED SILENTLY — a registry that fell over on a human comment
# would be useless on any tracker people also talk in.
#
# WHAT A BACKEND MUST PROVIDE, and all it must provide:
#   _reg_comments_json <id>   -> a JSON array of {text, created_at} on stdout, oldest first
#   _reg_comment_add   <id> <text>
#
# Requires: jq.

# Fields a caller may set on an entry. Anything else is rejected rather than silently stored:
# a typo'd field would fold in, never be read, and look like it took.
REG_FIELDS="repo branch worktree created status pr ready keep_task_open no_pr_needed note kind pr_url review_state waiting_on until"

# Status values a branch entry may carry. `no-change` is the shape `no-pr-needed` names — work
# that deliberately landed outside the repo — and is why "merged" is not the only terminal value.
# `reviewed` is the terminal value of a review entry (kind=review): the reviewer closed the review,
# whatever became of the author's PR.
REG_STATUSES="open pr-open merged no-change abandoned reviewed"

_reg_now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

_reg_die() { echo "tracker[$BATON_TRACKER_TYPE]: $*" >&2; exit 1; }

# --- validation -------------------------------------------------------------------------------
_reg_check_field() { # $1 = field name
  local f
  for f in $REG_FIELDS; do [ "$f" = "$1" ] && return 0; done
  _reg_die "unknown branch field '$1' (want: $REG_FIELDS)"
}

# `until` is a calendar date, compared as a string by scripts/parked.sh to call a parked task
# overdue. Anything else would fold in and silently never be overdue, so it is refused here.
_reg_check_until() { # $1 = value ("" clears it)
  [ -z "$1" ] || [[ "$1" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] \
    || _reg_die "until must be an ISO date (YYYY-MM-DD), got '$1'"
}

_reg_check_status() { # $1 = status value ("" is fine — it means "not being set")
  [ -n "$1" ] || return 0
  local s
  for s in $REG_STATUSES; do [ "$s" = "$1" ] && return 0; done
  _reg_die "unknown branch status '$1' (want: $REG_STATUSES)"
}

# --- writing ----------------------------------------------------------------------------------
# [--new] $1 = task id, then field=value pairs. Emits one appended entry.
#
# --new marks the entry as the start of a NEW EPOCH for its repo+branch group: the fold discards
# everything before it rather than overlaying onto it. `record-branch` passes it; `update-branch`
# never does.
#
# WHY. Without it the fold overlays key by key across a group's whole history, so re-recording a
# branch name a previous worktree already used inherits that worktree's terminal state — most
# dangerously `ready=yes` and `keep_task_open=yes`, which together are exactly the signal
# baton:cleanup-worktrees auto-removes a worktree on, with no prompt. That is reachable without
# anyone doing anything odd: the slug is derived from the bead's own title, so a second worktree
# for the same still-open leaf plausibly regenerates the SAME branch name, and a
# `naming.branch` template with no slug component (`"{jira}"`) makes it certain.
#
# An epoch marker rather than a list of fields for record-branch to reset: a reset list has to be
# updated every time a field is added to REG_FIELDS, and the failure mode of forgetting is a
# stale terminal flag on a live worktree — silent, and destructive in exactly one direction.
#
# --renamed-from <old> marks the entry as a RENAME EVENT: everything recorded under <old> (in the
# entry's repo) before it now belongs to the entry's branch. Only rename-branch passes it; it is
# not a field, so no update-branch can write one by accident.
_reg_append() {
  local epoch=no renamed_from=""
  while :; do
    case "${1:-}" in
      --new)          epoch=yes; shift ;;
      --renamed-from) renamed_from="${2:-}"; shift 2 ;;
      *) break ;;
    esac
  done
  local id="$1"; shift
  local args=() kv k v
  for kv in "$@"; do
    k="${kv%%=*}"; v="${kv#*=}"
    [ "$k" != "$kv" ] || _reg_die "expected field=value, got '$kv'"
    _reg_check_field "$k"
    [ "$k" != status ] || _reg_check_status "$v"
    [ "$k" != until ] || _reg_check_until "$v"
    args+=(--arg "$k" "$v")
  done
  local payload
  payload="$(jq -cn "${args[@]}" --arg _recorded "$(_reg_now)" --argjson _new \
    "$([ "$epoch" = yes ] && echo true || echo false)" --arg _renamed_from "$renamed_from" \
    '{baton:"branch", v:1} + ($ARGS.named | del(._recorded, ._new, ._renamed_from))
     + {recorded:$_recorded} + (if $_new then {new:true} else {} end)
     + (if $_renamed_from != "" then {renamed_from:$_renamed_from} else {} end)')" \
    || _reg_die "could not build the registry entry"
  _reg_comment_add "$id" "$payload"
}

# --- reading ----------------------------------------------------------------------------------
# THE FOLD. Reads the comment array on stdin, emits the folded branch entries on stdout.
#
# Kept as one jq program, and kept pure, so scripts/test-tracker.sh can exercise it with no
# tracker, no network and no backend at all — the registry decides what baton:cleanup-worktrees
# treats as finished, so its rules are pinned by tests rather than by a careful reading.
_reg_fold() {
  jq -c '
    # Parse each comment, keeping only well-formed registry entries. `try` rather than a regex:
    # a human comment that merely starts with "{" must be skipped, not fail the whole read.
    [ .[]
      | . as $c
      | (try (.text | fromjson) catch null) as $e
      | select($e != null and ($e | type) == "object" and $e.baton == "branch")
      | $e + {_at: ($c.created_at // $e.recorded // "")}
    ]
    # Oldest first. The comment stream is already ordered, but a backend that returns it any
    # other way must not silently invert which entry wins.
    | sort_by(._at)
    | map(select((.branch // "") != ""))

    # RENAMES. A rename event ({branch: new, renamed_from: old}, written by rename-branch) moves
    # every EARLIER entry recorded under the old name onto the new one, so the group keeps its
    # whole history under the name the branch has now. Applied in time order, which makes a chain
    # (a to b, then b to c) land everything on c. Entries recorded under the old name AFTER the
    # event are left alone: that name is free again, and a later record-branch may reuse it.
    # Repo scoping: an event names its repo; an entry stating another repo is not moved, and a
    # repo-less entry is (it names only the branch, which is the thing being renamed).
    | reduce .[] as $e ([];
        if (($e.renamed_from // "") != "") then
          map(if .branch == $e.renamed_from
                 and ((($e.repo // "") == "") or ((.repo // "") == "") or (.repo == $e.repo))
              then .branch = $e.branch else . end)
          + [$e]
        else . + [$e] end)
    | . as $all

    # WHICH REPOS A BRANCH NAME IS KNOWN IN. update-branch names only the branch — requiring a
    # repo just to flip a status would be friction on every call, for a collision that has never
    # occurred — so a repo-less entry has to find its group. Only entries stating a repo define
    # one.
    | ( reduce $all[] as $e ({};
          if (($e.repo // "") != "")
          then .[$e.branch] = (((.[$e.branch] // []) + [$e.repo]) | unique)
          else . end) ) as $repos

    # Expand a repo-less entry to one copy per repo that branch is known in. With none it stays a
    # single entry under the empty repo (the plain one-repo case, before anything named a repo);
    # with two it applies to both, as documented. Never a third group of its own — that is what
    # made an update-branch look like it took and then vanish from the folded view.
    | [ $all[]
        | . as $e
        | if (($e.repo // "") != "") then $e
          else ( ($repos[$e.branch] // []) as $rs
                 | if ($rs | length) == 0 then $e
                   else ($rs[] | . as $r | $e + {repo: $r}) end )
          end ]

    | group_by((.repo // "") + " " + .branch)
    | map(
        . as $g
        # EPOCHS. A `new:true` entry (written by record-branch) starts the group over: everything
        # before it belonged to a previous worktree that happened to use this branch name, and
        # overlaying onto it would carry the terminal flags of that worktree — ready,
        # keep_task_open, no_pr_needed, pr — onto a live one. Fold only from the last marker.
        # (No apostrophes in here: the whole fold is one single-quoted shell string.)
        #
        # An entry stream with no marker at all folds whole, exactly as before: entries written
        # by baton < 0.8.0, and any backend or hand-written comment that predates the flag, keep
        # their existing meaning rather than silently collapsing to one revision.
        | ( [ $g | to_entries[] | select(.value.new == true) | .key ] | last ) as $ep
        | ( if $ep == null then $g else $g[$ep:] end ) as $cur
        # Overlay key by key, oldest to newest: a partial update touches only what it names.
        | ( reduce $cur[] as $e ({}; . + ($e | del(.baton, .v, ._at, .recorded, .new, .renamed_from))) )
        + { created: ($cur | map(.created // empty) | first // ($cur[0]._at // "")),
            updated: ($cur[-1]._at // $cur[-1].recorded // ""),
            revisions: ($cur | length) }
        # The names this branch had before, oldest first. Present only when it was renamed, so
        # an entry that never was keeps exactly its old shape.
        + ( [ $cur[] | .renamed_from // empty ] as $prev
            | if ($prev | length) > 0 then {previous_branches: $prev} else {} end )
      )
    | sort_by(.created)
  '
}

# $1 = task id
_reg_list() {
  _reg_comments_json "$1" | _reg_fold
}

# $1 = task id, $2 = branch, then field=value pairs. Appends a partial entry naming the branch.
#
# Matching is on the branch name alone unless a repo=… is given. A task with the same branch name
# in two repos is possible and vanishingly rare; making every caller pass a repo to update a
# status would be friction on the common path for a case that has never occurred.
#
# branch= is REFUSED. `branch` is the group key, not a field an update can overlay: before this
# check, `update-branch <id> old branch=new` was accepted and appended a partial entry under the
# NEW name — a second group holding only what the update named — while the old group, worktree
# and all, stayed exactly as it was. The registry showed the old name and the call looked like it
# took. Renaming is rename-branch's job.
_reg_update() {
  local id="$1" branch="$2"; shift 2
  [ -n "$branch" ] || _reg_die "update-branch needs a branch"
  local kv
  for kv in "$@"; do
    case "$kv" in
      branch=*) _reg_die "update-branch cannot change the branch name — use: rename-branch $id $branch ${kv#branch=}" ;;
    esac
  done
  _reg_append "$id" "branch=$branch" "$@"
}

# $1 = task id, $2 = old branch, $3 = new branch, $4 = repo name (optional).
# Appends one rename event; the fold moves the old group's history onto the new name.
#
# Refused, with nothing written, when:
#   - the old name has no entry: there is nothing to rename, and an event that moved nothing
#     would still read in the log as a rename that happened;
#   - the old name is known in two repos and no repo was given: which one is ambiguous;
#   - the new name already has an entry in that repo: two histories would merge into one group,
#     and the overlay would let either one's terminal flags win over the other's.
_reg_rename() {
  local id="$1" old="$2" new="$3" repo="${4:-}"
  [ -n "$old" ] && [ -n "$new" ] || _reg_die "rename-branch needs <old-branch> <new-branch>"
  [ "$old" != "$new" ] || _reg_die "rename-branch: '$old' is already the branch's name"
  case "$new" in *$'\n'*|*$'\r'*) _reg_die "rename-branch: the new name contains a line break" ;; esac
  local cur matches n
  cur="$(_reg_list "$id")" || _reg_die "rename-branch: could not read the registry of $id"
  # The repos the old name is recorded in (the fold gives "" for the plain one-repo case).
  matches="$(jq -c --arg b "$old" --arg r "$repo" \
    '[ .[] | select(.branch == $b and ($r == "" or (.repo // "") == $r)) | (.repo // "") ] | unique' \
    <<<"$cur")" || _reg_die "rename-branch: could not read the registry of $id"
  n="$(jq 'length' <<<"$matches")"
  [ "$n" -gt 0 ] || _reg_die "rename-branch: $id has no branch entry '$old'${repo:+ in repo '$repo'}"
  [ "$n" -eq 1 ] \
    || _reg_die "rename-branch: '$old' is recorded in more than one repo ($(jq -r 'join(", ")' <<<"$matches")) — pass --repo"
  repo="$(jq -r '.[0]' <<<"$matches")"
  if jq -e --arg b "$new" --arg r "$repo" \
       'any(.[]; .branch == $b and ((.repo // "") == $r or $r == "" or (.repo // "") == ""))' \
       <<<"$cur" >/dev/null; then
    _reg_die "rename-branch: $id already has a branch entry '$new'${repo:+ in repo '$repo'} — renaming onto it would merge two histories"
  fi
  _reg_append --renamed-from "$old" "$id" ${repo:+"repo=$repo"} "branch=$new"
}
