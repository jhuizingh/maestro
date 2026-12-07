use super::*;
use serde_json::{Value, json};

const NOW: &str = "2026-12-04T12:00:00Z";

fn d(v: Value) -> Derived {
    let i: Inputs = serde_json::from_value(v).expect("inputs");
    derive(&i, crate::parse_time(NOW).unwrap())
}

/// The shorthand the old task-state.sh tests used: verdict, status, merged, has_work, dirty.
fn t(verdict: &str, status: &str, merged: &str, has_work: &str, dirty: &str) -> Value {
    json!({
        "verdict": {"verdict": verdict},
        "tracker": {"status": status},
        "git": {"branch": "yes", "merged": merged, "has_work": has_work, "dirty": dirty},
    })
}

fn with(mut base: Value, path: &[&str], v: Value) -> Value {
    let mut cur = &mut base;
    for (n, k) in path.iter().enumerate() {
        if n + 1 == path.len() {
            cur[*k] = v;
            break;
        }
        if cur.get(*k).is_none() {
            cur[*k] = json!({});
        }
        cur = cur.get_mut(*k).unwrap();
    }
    base
}

fn pr(base: Value, state: &str) -> Value {
    with(base, &["change"], json!({"state": state, "number": 42}))
}

fn state(v: Value) -> String {
    d(v).compat.state
}

fn pos(v: Value) -> (String, String) {
    let x = d(v);
    (token(x.phase), token(x.ball))
}

fn has_flag(v: Value, f: Flag) -> bool {
    d(v).flags.contains(&f)
}

fn notes(v: Value) -> String {
    d(v).notes.join(" ~ ")
}

// ----- the old ladder, through the compatibility rendering --------------------------------------

#[test]
fn evidence_ladder() {
    assert_eq!(state(t("not-ready", "open", "no", "no", "no")), "unstarted");
    assert_eq!(
        state(t("not-ready", "in_progress", "no", "yes", "no")),
        "in-progress"
    );
    assert_eq!(
        state(t("not-ready", "in_progress", "no", "no", "yes")),
        "in-progress"
    );
    let open = pr(t("not-ready", "in_progress", "no", "yes", "no"), "open");
    assert_eq!(
        state(with(
            open.clone(),
            &["change", "checks"],
            json!({"pending": ["validate"]})
        )),
        "waiting-on-ci"
    );
    assert_eq!(state(open.clone()), "waiting-on-human");
    let red = with(
        open.clone(),
        &["change", "checks"],
        json!({"failing": ["validate", "identity"]}),
    );
    assert_eq!(state(red.clone()), "waiting-on-human");
    assert!(d(red).reason.contains("FAILING: validate, identity"));
    let both = with(
        open,
        &["change", "checks"],
        json!({"failing": ["validate"], "pending": ["schema"]}),
    );
    assert_eq!(state(both), "waiting-on-human");
    assert_eq!(
        state(pr(t("not-ready", "open", "no", "yes", "no"), "closed")),
        "waiting-on-human"
    );
}

#[test]
fn merged_but_not_finished() {
    assert_eq!(
        state(pr(
            t("not-ready", "in_progress", "yes", "no", "no"),
            "merged"
        )),
        "merged-needs-finish"
    );
    let closed = t("looks-done-unlabeled", "closed", "yes", "no", "no");
    assert_eq!(state(closed.clone()), "merged-needs-finish");
    assert!(d(closed).reason.contains("already closed"));
    let disagree = with(
        pr(t("not-ready", "unknown", "yes", "no", "no"), "open"),
        &["change", "checks"],
        json!({"pending": ["validate"]}),
    );
    assert_eq!(state(disagree), "merged-needs-finish");
}

#[test]
fn a_closed_bead_is_never_unstarted() {
    let labeled = with(
        t("label-state-mismatch", "closed", "no", "no", "no"),
        &["tracker", "labels"],
        json!([READY]),
    );
    assert_eq!(state(labeled), "done-awaiting-delete");
    let unlabeled = t("not-ready", "closed", "no", "no", "no");
    assert_eq!(state(unlabeled.clone()), "done-awaiting-delete");
    assert!(d(unlabeled).next.contains("baton:finish"));
    let outstanding = t("not-ready", "closed", "no", "yes", "no");
    assert_eq!(state(outstanding.clone()), "in-progress");
    assert!(notes(outstanding).contains("CLOSED while the branch still has work"));
    assert_eq!(
        state(pr(t("not-ready", "closed", "no", "yes", "no"), "open")),
        "waiting-on-human"
    );
    assert_eq!(
        state(with(
            t("not-ready", "closed", "no", "no", "no"),
            &["tracker", "unblocks"],
            json!(["jbh-2ri"])
        )),
        "done-followups-elsewhere"
    );
}

#[test]
fn done_family() {
    let ready = |labels: Value, status: &str| {
        with(
            t("confirmed-ready", status, "yes", "no", "no"),
            &["tracker", "labels"],
            labels,
        )
    };
    assert_eq!(
        state(ready(json!([READY]), "closed")),
        "done-awaiting-delete"
    );
    assert_eq!(
        state(ready(json!([READY, KEEP_OPEN]), "open")),
        "done-followups-elsewhere"
    );
    let unblocks = with(
        ready(json!([READY]), "closed"),
        &["tracker", "unblocks"],
        json!(["jbh-2ri"]),
    );
    assert_eq!(state(unblocks.clone()), "done-followups-elsewhere");
    assert!(d(unblocks).reason.contains("jbh-2ri"));
    let outside = with(
        t("confirmed-ready", "closed", "no", "no", "no"),
        &["tracker", "labels"],
        json!([READY, NO_PR]),
    );
    assert_eq!(state(outside), "done-awaiting-delete");
}

#[test]
fn blockers_rank_below_anything_further_along() {
    let b = |v: Value| with(v, &["tracker", "blockers"], json!(["jbh-du9"]));
    assert_eq!(
        state(b(t("not-ready", "open", "no", "no", "no"))),
        "blocked"
    );
    assert_eq!(
        state(b(t("not-ready", "in_progress", "no", "yes", "no"))),
        "blocked"
    );
    let open = b(pr(t("not-ready", "open", "no", "yes", "no"), "open"));
    assert_eq!(state(open.clone()), "waiting-on-human");
    assert!(notes(open).contains("jbh-du9"));
    assert!(
        notes(with(
            t("not-ready", "in_progress", "no", "yes", "no"),
            &["tracker", "unblocks"],
            json!(["jbh-2ri"])
        ))
        .contains("unblocks jbh-2ri")
    );
}

#[test]
fn degraded_signals_never_become_confident() {
    assert_eq!(state(json!({})), "unknown");
    assert!(notes(t("not-ready", "unknown", "no", "yes", "no")).contains("bead lookup FAILED"));
    let unmerged = t("not-ready", "open", "unknown", "yes", "no");
    assert_eq!(state(unmerged.clone()), "in-progress");
    assert!(notes(unmerged).contains("safe direction"));
    let unreadable = with(
        t("unknown", "closed", "no", "no", "no"),
        &["tracker", "labels"],
        json!([READY]),
    );
    assert_eq!(state(unreadable), "unknown");
    assert_eq!(state(t("unknown", "open", "no", "no", "no")), "unstarted");
    let mismatch = with(
        with(
            t("label-state-mismatch", "open", "no", "yes", "no"),
            &["tracker", "labels"],
            json!([READY]),
        ),
        &["verdict", "reason"],
        json!("branch not merged (merged=no)"),
    );
    assert_eq!(state(mismatch.clone()), "in-progress");
    assert!(notes(mismatch).contains("ANOMALY"));
    assert!(
        notes(with(
            t("not-ready", "open", "no", "yes", "no"),
            &["tracker", "labels"],
            json!([KEEP_OPEN])
        ))
        .contains("only means something alongside")
    );
}

#[test]
fn input_hygiene() {
    let contains = with(
        t("confirmed-ready", "closed", "yes", "no", "no"),
        &["tracker", "labels"],
        json!(["dont-keep-task-open", READY]),
    );
    assert_eq!(state(contains), "done-awaiting-delete");
    assert!(serde_json::from_value::<Inputs>(json!({"git": {"merged": "maybe"}})).is_err());
    assert_eq!(
        state(t("probably-fine", "open", "no", "no", "no")),
        "unstarted"
    );
    assert_eq!(
        d(with(
            t("confirmed-ready", "closed", "yes", "no", "no"),
            &["tracker", "labels"],
            json!([READY])
        ))
        .compat
        .label,
        "done, waiting on worktree delete"
    );
}

#[test]
fn review_tasks_compat() {
    let r = |v: Value| with(v, &["kind"], json!("review"));
    let open = r(pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"));
    assert_eq!(state(open), "reviewing");
    let merged = r(pr(
        t("looks-done-unlabeled", "in_progress", "yes", "no", "no"),
        "merged",
    ));
    assert_eq!(state(merged.clone()), "reviewing");
    assert!(d(merged).next.contains("baton:finish"));
    let closed_labeled = with(
        r(pr(
            t("confirmed-ready", "closed", "unknown", "unknown", "unknown"),
            "open",
        )),
        &["tracker", "labels"],
        json!([READY]),
    );
    assert_eq!(state(closed_labeled), "done-awaiting-delete");
    assert_eq!(
        state(r(pr(
            t("not-ready", "closed", "unknown", "unknown", "unknown"),
            "open"
        ))),
        "done-awaiting-delete"
    );
    let rs = with(
        r(t("not-ready", "open", "unknown", "unknown", "unknown")),
        &["review", "state"],
        json!("CHANGES_REQUESTED"),
    );
    assert!(d(rs).reason.contains("CHANGES_REQUESTED"));
    let unpushed = with(
        r(t("not-ready", "open", "unknown", "unknown", "unknown")),
        &["git", "unpushed"],
        json!("yes"),
    );
    assert!(notes(unpushed).contains("only in this worktree"));
    let seven = with(
        r(t("not-ready", "open", "unknown", "unknown", "unknown")),
        &["change"],
        json!({"number": 7}),
    );
    assert_eq!(d(seven).compat.label, "reviewing PR #7");
}

// ----- phase, ball and flags ---------------------------------------------------------------------

#[test]
fn mapping_from_the_old_states() {
    assert_eq!(
        pos(t("not-ready", "open", "no", "no", "no")),
        ("active".into(), "me".into())
    );
    assert_eq!(
        pos(with(
            t("not-ready", "open", "no", "no", "no"),
            &["tracker", "blockers"],
            json!(["x-1"])
        )),
        ("active".into(), "dependency".into())
    );
    let open = pr(t("not-ready", "in_progress", "no", "yes", "no"), "open");
    assert_eq!(
        pos(with(
            open.clone(),
            &["change", "checks"],
            json!({"pending": ["v"]})
        )),
        ("in-review".into(), "ci".into())
    );
    assert_eq!(pos(open), ("in-review".into(), "me".into()));
    assert_eq!(
        pos(pr(
            t("not-ready", "in_progress", "yes", "no", "no"),
            "merged"
        )),
        ("landed".into(), "me".into())
    );
    assert_eq!(
        pos(with(
            t("confirmed-ready", "closed", "yes", "no", "no"),
            &["tracker", "labels"],
            json!([READY])
        )),
        ("done".into(), "nobody".into())
    );
    assert_eq!(
        pos(with(
            t("confirmed-ready", "open", "yes", "no", "no"),
            &["tracker", "labels"],
            json!([READY, KEEP_OPEN])
        )),
        ("done".into(), "nobody".into())
    );
}

#[test]
fn queued_without_a_branch() {
    let v = json!({"tracker": {"status": "open"}, "git": {"branch": "no"}});
    assert_eq!(pos(v.clone()), ("queued".into(), "me".into()));
    assert_eq!(
        pos(with(v, &["tracker", "blockers"], json!(["x-2"]))),
        ("queued".into(), "dependency".into())
    );
    assert_eq!(pos(json!({})), ("queued".into(), "unknown".into()));
}

#[test]
fn nothing_known_is_unknown() {
    let x = d(json!({}));
    assert_eq!(x.ball, Ball::Unknown);
    assert_eq!(x.group, Group::Unknown);
    // a branch whose git state could not be read
    assert_eq!(
        pos(json!({"tracker": {"status": "open"}, "git": {"branch": "yes"}})),
        ("active".into(), "unknown".into())
    );
}

#[test]
fn review_balls() {
    let base = pr(t("not-ready", "in_progress", "no", "yes", "no"), "open");
    let req = with(
        with(
            base.clone(),
            &["change", "review_decision"],
            json!("review_required"),
        ),
        &["change", "review_requests"],
        json!(["sam", "pat"]),
    );
    let x = d(req);
    assert_eq!((x.phase, x.ball), (Phase::InReview, Ball::Reviewer));
    assert_eq!(x.who, vec!["sam", "pat"]);
    assert_eq!(x.headline, "in-review · reviewer (sam, pat)");
    let approved = with(
        with(
            base.clone(),
            &["change", "review_decision"],
            json!("approved"),
        ),
        &["tracker", "assignee"],
        json!("Jo"),
    );
    let x = d(approved);
    assert_eq!((x.ball, x.who), (Ball::Me, vec!["Jo".to_string()]));
    let changes = with(
        base.clone(),
        &["change", "review_decision"],
        json!("changes_requested"),
    );
    assert_eq!(pos(changes.clone()), ("in-review".into(), "me".into()));
    // changes requested and a session on it: back to active
    assert_eq!(
        pos(with(changes, &["sessions"], json!([{"status": "working"}]))),
        ("active".into(), "agent".into())
    );
}

#[test]
fn red_checks_flag_and_hand_the_ball_to_the_driver() {
    let v = with(
        pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
        &["change", "checks"],
        json!({"failing": ["test"], "pending": ["lint"]}),
    );
    let x = d(v);
    assert_eq!((x.phase, x.ball), (Phase::InReview, Ball::Me));
    assert_eq!(x.flags, vec![Flag::CiFailing]);
    assert_eq!(x.headline, "in-review · me  ⚠ ci-failing");
}

#[test]
fn conflicts() {
    let v = with(
        pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
        &["change", "mergeable"],
        json!("no"),
    );
    assert!(has_flag(v, Flag::Conflicts));
}

#[test]
fn draft_is_active() {
    let v = with(
        pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
        &["change", "draft"],
        json!(true),
    );
    assert_eq!(pos(v), ("active".into(), "me".into()));
}

#[test]
fn closed_pr_goes_back_to_active() {
    assert_eq!(
        pos(pr(
            t("not-ready", "in_progress", "no", "yes", "no"),
            "closed"
        )),
        ("active".into(), "me".into())
    );
}

#[test]
fn closed_task_back_edges() {
    // closed with unlanded work and no open PR: dropped
    assert_eq!(
        pos(t("not-ready", "closed", "no", "yes", "no")),
        ("dropped".into(), "nobody".into())
    );
    // closed with nothing to land: done
    assert_eq!(
        pos(t("not-ready", "closed", "no", "no", "no")),
        ("done".into(), "nobody".into())
    );
    // closed and merged, but finish never labeled it
    let x = d(t("looks-done-unlabeled", "closed", "yes", "no", "no"));
    assert_eq!((x.phase, x.ball), (Phase::Done, Ball::Me));
    assert!(x.flags.contains(&Flag::NeedsFinish));
    // a closed PR then a closed task: dropped
    assert_eq!(
        pos(pr(t("not-ready", "closed", "no", "yes", "no"), "closed")),
        ("dropped".into(), "nobody".into())
    );
}

#[test]
fn no_pr_needed_is_landed() {
    let v = with(
        t("not-ready", "in_progress", "no", "no", "no"),
        &["tracker", "labels"],
        json!([NO_PR]),
    );
    assert_eq!(pos(v), ("landed".into(), "me".into()));
}

#[test]
fn needs_finish_waits_for_the_grace_period() {
    let merged = |at: &str| {
        with(
            pr(t("not-ready", "in_progress", "yes", "no", "no"), "merged"),
            &["change", "merged_at"],
            json!(at),
        )
    };
    assert!(!has_flag(merged("2026-12-04T11:45:00Z"), Flag::NeedsFinish));
    assert!(has_flag(merged("2026-12-04T11:00:00Z"), Flag::NeedsFinish));
    // no merge time known: raised at once
    assert!(has_flag(
        pr(t("not-ready", "in_progress", "yes", "no", "no"), "merged"),
        Flag::NeedsFinish
    ));
}

#[test]
fn sessions_set_the_ball() {
    let base = t("not-ready", "in_progress", "no", "yes", "no");
    assert_eq!(
        pos(with(
            base.clone(),
            &["sessions"],
            json!([{"status": "working"}])
        ))
        .1,
        "agent"
    );
    assert_eq!(
        pos(with(
            base.clone(),
            &["sessions"],
            json!([{"status": "needs_input"}])
        ))
        .1,
        "me"
    );
    assert_eq!(
        pos(with(base.clone(), &["tracker", "open_decisions"], json!(2))).1,
        "me"
    );
    // a working session outranks a blocker edge
    let both = with(
        with(base.clone(), &["sessions"], json!([{"status": "working"}])),
        &["tracker", "blockers"],
        json!(["x-3"]),
    );
    assert_eq!(pos(both).1, "agent");
    assert!(has_flag(
        with(base, &["sessions"], json!([{"status": "dead"}])),
        Flag::SessionDead
    ));
}

#[test]
fn stalled() {
    let declared = with(
        t("not-ready", "in_progress", "no", "yes", "no"),
        &["tracker", "declared"],
        json!({"state": "working"}),
    );
    // declared working, no session at all: the agent is not there
    let x = d(with(declared.clone(), &["sessions"], json!([])));
    assert_eq!(x.ball, Ball::Agent);
    assert!(x.flags.contains(&Flag::Stalled));
    // sessions not read: no evidence either way
    assert!(!has_flag(declared.clone(), Flag::Stalled));
    // a working session but nothing for hours
    let quiet = with(
        with(declared, &["sessions"], json!([{"status": "working"}])),
        &["last_activity"],
        json!("2026-12-04T08:00:00Z"),
    );
    assert!(has_flag(quiet, Flag::Stalled));
}

#[test]
fn declared_state_sets_the_ball() {
    let dec = |s: Value| {
        with(
            t("not-ready", "in_progress", "no", "yes", "no"),
            &["tracker", "declared"],
            s,
        )
    };
    let x = d(dec(
        json!({"state": "blocked", "on": "security sign-off", "until": "2026-12-10"}),
    ));
    assert_eq!((x.phase, x.ball), (Phase::Active, Ball::External));
    assert_eq!(x.who, vec!["security sign-off"]);
    assert_eq!(x.until.as_deref(), Some("2026-12-10"));
    assert_eq!(
        x.headline,
        "active · external (security sign-off, until 2026-12-10)"
    );
    assert!(!x.flags.contains(&Flag::Overdue));
    assert_eq!(
        pos(dec(json!({"state": "paused", "why": "later"}))).1,
        "nobody"
    );
    assert_eq!(
        pos(dec(
            json!({"state": "waiting-until", "until": "2026-12-20"})
        ))
        .1,
        "date"
    );
    assert_eq!(pos(dec(json!({"state": "waiting-on-me"}))).1, "me");
    assert_eq!(
        pos(dec(
            json!({"state": "waiting-on-action", "on": "run the import once"})
        ))
        .1,
        "me"
    );
    assert_eq!(pos(dec(json!({"state": "working"}))).1, "agent");
    // a declared parking state holds in review too (a release freeze)
    let frozen = with(
        with(
            pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
            &["change", "checks"],
            json!({"pending": ["v"]}),
        ),
        &["tracker", "declared"],
        json!({"state": "blocked", "on": "release freeze"}),
    );
    assert_eq!(pos(frozen), ("in-review".into(), "external".into()));
    // so does an action the user has to take (check the preview deploy), over pending checks
    let act = with(
        with(
            pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
            &["change", "checks"],
            json!({"pending": ["v"]}),
        ),
        &["tracker", "declared"],
        json!({"state": "waiting-on-action", "on": "check the preview deploy"}),
    );
    assert_eq!(pos(act), ("in-review".into(), "me".into()));
}

#[test]
fn overdue() {
    let v = with(
        t("not-ready", "in_progress", "no", "yes", "no"),
        &["tracker", "declared"],
        json!({"state": "waiting-until", "until": "2026-12-01"}),
    );
    let x = d(v);
    assert!(x.flags.contains(&Flag::Overdue));
    assert_eq!(x.ball, Ball::Date);
}

#[test]
fn declared_stale_when_the_facts_disagree() {
    let merged = with(
        pr(t("not-ready", "in_progress", "yes", "no", "no"), "merged"),
        &["tracker", "declared"],
        json!({"state": "waiting-on-review"}),
    );
    let x = d(merged);
    assert_eq!((x.phase, x.ball), (Phase::Landed, Ball::Me));
    assert!(x.flags.contains(&Flag::DeclaredStale));
    // paused while a session is visibly working
    let busy = with(
        with(
            t("not-ready", "in_progress", "no", "yes", "no"),
            &["tracker", "declared"],
            json!({"state": "paused", "why": "x"}),
        ),
        &["sessions"],
        json!([{"status": "working"}]),
    );
    let x = d(busy);
    assert_eq!(x.ball, Ball::Agent);
    assert!(x.flags.contains(&Flag::DeclaredStale));
    // done-pending-cleanup with nothing landed
    assert!(has_flag(
        with(
            t("not-ready", "in_progress", "no", "yes", "no"),
            &["tracker", "declared"],
            json!({"state": "done-pending-cleanup"})
        ),
        Flag::DeclaredStale
    ));
    // a label that the evidence contradicts
    assert!(has_flag(
        with(
            t("label-state-mismatch", "open", "no", "yes", "no"),
            &["tracker", "labels"],
            json!([READY])
        ),
        Flag::DeclaredStale
    ));
}

#[test]
fn unreadable_done_family_is_unknown() {
    let v = with(
        t("unknown", "open", "no", "no", "no"),
        &["tracker", "labels"],
        json!([READY]),
    );
    assert_eq!(pos(v), ("active".into(), "unknown".into()));
}

#[test]
fn unpushed() {
    assert!(has_flag(
        with(
            t("not-ready", "in_progress", "no", "yes", "no"),
            &["git", "unpushed"],
            json!(true)
        ),
        Flag::Unpushed
    ));
}

#[test]
fn review_task_machine() {
    let r = |rs: &str| {
        with(
            with(
                pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
                &["kind"],
                json!("review"),
            ),
            &["review", "state"],
            json!(rs),
        )
    };
    assert_eq!(pos(r("NONE")), ("reviewing".into(), "me".into()));
    assert_eq!(
        pos(r("CHANGES_REQUESTED")),
        ("reviewed".into(), "author".into())
    );
    assert_eq!(pos(r("approved")), ("reviewed".into(), "nobody".into()));
    assert_eq!(pos(r("COMMENTED")), ("reviewed".into(), "nobody".into()));
    assert_eq!(pos(r("DISMISSED")), ("reviewing".into(), "me".into()));
    assert_eq!(pos(r("unknown")), ("reviewing".into(), "unknown".into()));
    assert_eq!(
        pos(with(
            r("APPROVED"),
            &["review", "pushed_since"],
            json!("yes")
        )),
        ("reviewing".into(), "me".into())
    );
    // the author's PR merged: we close the review
    assert_eq!(
        pos(with(r("APPROVED"), &["change", "state"], json!("merged"))),
        ("reviewed".into(), "me".into())
    );
    assert_eq!(
        pos(with(r("APPROVED"), &["tracker", "status"], json!("closed"))),
        ("done".into(), "nobody".into())
    );
    // the author's commits are never ours: no landed, no needs-finish
    let x = d(with(r("NONE"), &["git", "merged"], json!("yes")));
    assert_eq!(x.phase, Phase::Reviewing);
    assert!(!x.flags.contains(&Flag::NeedsFinish));
}

fn changes_requested_review() -> Value {
    let v = with(
        with(
            pr(t("not-ready", "in_progress", "no", "no", "no"), "open"),
            &["kind"],
            json!("review"),
        ),
        &["review"],
        json!({"state": "CHANGES_REQUESTED", "pushed_since": "no", "author": "pat"}),
    );
    with(v, &["tracker", "labels"], json!(["pr-review"]))
}

#[test]
fn a_review_waiting_on_the_author_is_blocked_on_them() {
    let x = d(changes_requested_review());
    assert_eq!((x.phase, x.ball), (Phase::Reviewed, Ball::Author));
    assert_eq!(x.group, Group::Blocked);
    assert_eq!(x.who, vec!["pat"]);
    assert_eq!(x.headline, "reviewed · author (pat)");
}

#[test]
fn a_declared_blocked_review_is_blocked_on_its_on() {
    let blocked = json!({"state": "blocked", "on": "pat: fix the migration"});
    let v = with(
        changes_requested_review(),
        &["tracker", "declared"],
        blocked,
    );
    let x = d(v.clone());
    assert_eq!((x.ball, x.group), (Ball::External, Group::Blocked));
    assert_eq!(x.who, vec!["pat: fix the migration"]);
    assert!(x.flags.is_empty(), "{:?}", x.flags);
    // A session attached and idle, or waiting at its prompt, changes nothing.
    for s in ["idle", "needs_input", "working"] {
        let x = d(with(v.clone(), &["sessions"], json!([{"status": s}])));
        assert_eq!((x.ball, x.group), (Ball::External, Group::Blocked), "{s}");
        assert!(!x.flags.contains(&Flag::DeclaredStale), "{s}");
    }
    // Before our review too: the declaration holds over reviewing · me.
    let none = with(v.clone(), &["review", "state"], json!("NONE"));
    assert_eq!(d(none).ball, Ball::External);
}

#[test]
fn the_author_acting_outranks_a_declared_blocked_review() {
    let blocked = json!({"state": "blocked", "on": "pat"});
    let v = with(
        changes_requested_review(),
        &["tracker", "declared"],
        blocked,
    );
    let pushed = d(with(v.clone(), &["review", "pushed_since"], json!("yes")));
    assert_eq!((pushed.phase, pushed.ball), (Phase::Reviewing, Ball::Me));
    assert_eq!(pushed.group, Group::NeedsAPerson);
    assert!(pushed.flags.contains(&Flag::DeclaredStale));
    for st in ["merged", "closed"] {
        let x = d(with(v.clone(), &["change", "state"], json!(st)));
        assert_eq!(x.ball, Ball::Me, "{st}");
        assert!(x.flags.contains(&Flag::DeclaredStale), "{st}");
    }
    // An action of the user's is theirs whatever the author did: not stale.
    let action = json!({"state": "waiting-on-action", "on": "rerun the tests locally"});
    let v = with(changes_requested_review(), &["tracker", "declared"], action);
    let x = d(with(v, &["review", "pushed_since"], json!("yes")));
    assert_eq!(x.ball, Ball::Me);
    assert!(!x.flags.contains(&Flag::DeclaredStale));
}

#[test]
fn groups() {
    assert_eq!(Ball::Agent.group(), Group::Moving);
    assert_eq!(Ball::Ci.group(), Group::Moving);
    assert_eq!(Ball::Reviewer.group(), Group::NeedsAPerson);
    assert_eq!(Ball::Dependency.group(), Group::Blocked);
    assert_eq!(Ball::External.group(), Group::Blocked);
    assert_eq!(Ball::Author.group(), Group::Blocked);
    assert_eq!(Ball::Date.group(), Group::Parked);
    assert_eq!(Ball::Nobody.group(), Group::Parked);
}

#[test]
fn serialises_with_the_contract_tokens() {
    let x = d(with(
        pr(t("not-ready", "in_progress", "no", "yes", "no"), "open"),
        &["change", "checks"],
        json!({"failing": ["t"]}),
    ));
    let v = serde_json::to_value(&x).unwrap();
    assert_eq!(v["phase"], "in-review");
    assert_eq!(v["flags"], json!(["ci-failing"]));
    assert_eq!(v["group"], "needs-a-person");
    assert_eq!(v["compat"]["state"], "waiting-on-human");
    assert_eq!(
        x.position(),
        json!({"phase": "in-review", "ball": "me", "who": [], "until": null, "flags": ["ci-failing"]})
    );
}

#[test]
fn a_declaration_never_hides_an_unknown() {
    let v = with(
        with(
            t("unknown", "open", "no", "no", "no"),
            &["tracker", "labels"],
            json!([READY]),
        ),
        &["tracker", "declared"],
        json!({"state": "paused", "why": "x"}),
    );
    assert_eq!(pos(v).1, "unknown");
}
