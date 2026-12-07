//! The workflow state model (baton/references/workflow-state.md): one task's phase, ball and
//! flags, derived from facts the caller gathered.
//!
//! [`derive`] is a pure function. Every input is passed in, nothing is looked up, and a fact the
//! caller could not read is `unknown` and is never resolved into a confident answer. That keeps it
//! testable without a repo, a tracker or a network, and lets any reader compute it for any task.
//!
//! It also renders the older single-token vocabulary (`compat`: `unstarted`, `waiting-on-ci`, …)
//! that `scripts/task-state.sh` returned before the model existed, with its reason, next step and
//! notes, so its callers keep working until they move to phase and ball.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

/// How long a task may sit `landed` before `needs-finish` is raised.
pub const NEEDS_FINISH_GRACE_MINUTES: i64 = 30;
/// How long a task whose ball is `agent` may go without activity before `stalled` is raised.
pub const STALLED_HOURS: i64 = 3;

const READY: &str = "ready-for-worktree-delete";
const KEEP_OPEN: &str = "keep-task-open";
const NO_PR: &str = "no-pr-needed";

// ---------------------------------------------------------------------------------------------
// Inputs

/// A yes/no fact that may not have been readable. Accepts `"yes"`, `"no"`, `"unknown"`, `""`
/// (unknown), `true`, `false` and `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tri {
    Yes,
    No,
    #[default]
    Unknown,
}

impl<'de> Deserialize<'de> for Tri {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::Bool(true) => Ok(Tri::Yes),
            serde_json::Value::Bool(false) => Ok(Tri::No),
            serde_json::Value::Null => Ok(Tri::Unknown),
            serde_json::Value::String(s) => match s.as_str() {
                "yes" => Ok(Tri::Yes),
                "no" => Ok(Tri::No),
                "unknown" | "" => Ok(Tri::Unknown),
                o => Err(serde::de::Error::custom(format!(
                    "expected yes, no or unknown, got '{o}'"
                ))),
            },
            o => Err(serde::de::Error::custom(format!(
                "expected yes, no or unknown, got {o}"
            ))),
        }
    }
}

/// Everything the derivation is given. Every field may be left out.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Inputs {
    /// `task` (default) or `review`.
    pub kind: Option<String>,
    pub tracker: Tracker,
    /// The change request's observed state; absent when there is none or it was not read.
    pub change: Option<ChangeState>,
    pub git: Git,
    /// The task's agent sessions; absent when not read (an empty list means none exist).
    pub sessions: Option<Vec<SessionFact>>,
    /// `cleanup-verdict.sh`'s answer, which owns "is this finished".
    pub verdict: Verdict,
    /// Review tasks only.
    pub review: Review,
    /// The newest activity on the task (RFC 3339), for `stalled`.
    pub last_activity: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Tracker {
    /// `open`, `in_progress`, `blocked`, `closed` or `unknown` (the lookup failed).
    pub status: String,
    pub labels: Vec<String>,
    /// The driver: who `me` is.
    pub assignee: Option<String>,
    /// The declared state, as `tracker.sh get` returns it.
    pub declared: Option<Declared>,
    /// Ids of OPEN tasks blocking this one. The caller filters by status.
    pub blockers: Vec<String>,
    /// Ids of OPEN tasks this one blocks.
    pub unblocks: Vec<String>,
    /// Unresolved decisions waiting on the driver.
    pub open_decisions: u32,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker {
            status: "unknown".into(),
            labels: vec![],
            assignee: None,
            declared: None,
            blockers: vec![],
            unblocks: vec![],
            open_decisions: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Declared {
    pub state: String,
    pub on: Option<String>,
    pub until: Option<String>,
    pub why: Option<String>,
    pub next: Option<String>,
}

/// The forge seam's change object, the fields the model reads (references/forge.md).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChangeState {
    /// `open`, `merged`, `closed`, or empty when only the number is known.
    pub state: String,
    pub number: Option<u64>,
    pub draft: bool,
    pub merged_at: Option<String>,
    /// `yes`, `no` (conflicts) or `unknown`.
    pub mergeable: Option<String>,
    pub checks: Checks,
    /// `approved`, `changes_requested`, `review_required`, or none.
    pub review_decision: Option<String>,
    pub review_requests: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Checks {
    pub failing: Vec<String>,
    pub pending: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Git {
    /// A branch or worktree exists for the task.
    pub branch: Tri,
    /// Merged into the default branch (`merge-state.sh`).
    pub merged: Tri,
    /// Commits the base does not have.
    pub has_work: Tri,
    /// Uncommitted changes.
    pub dirty: Tri,
    /// Commits of ours that exist only on this machine.
    pub unpushed: Tri,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SessionFact {
    /// state.md's session status, or `dead` when the caller found its process gone.
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Verdict {
    /// `confirmed-ready`, `looks-done-unlabeled`, `label-state-mismatch`, `not-ready`, `unknown`.
    pub verdict: String,
    pub reason: String,
}

impl Default for Verdict {
    fn default() -> Self {
        Verdict {
            verdict: "unknown".into(),
            reason: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Review {
    /// Our effective review (`review-state.sh`): `APPROVED`, `CHANGES_REQUESTED`, `DISMISSED`,
    /// `COMMENTED`, `NONE` or `unknown`. Case is ignored.
    pub state: String,
    /// The author pushed since our latest review.
    pub pushed_since: Tri,
    /// The change's author: `who` while the ball is theirs.
    pub author: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Outputs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Queued,
    Active,
    InReview,
    Landed,
    Done,
    Dropped,
    /// Review tasks: our review is not submitted, or the author pushed since.
    Reviewing,
    /// Review tasks: our latest review stands.
    Reviewed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ball {
    Agent,
    Me,
    Reviewer,
    Author,
    Ci,
    Dependency,
    External,
    Date,
    Nobody,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flag {
    Stalled,
    SessionDead,
    CiFailing,
    Conflicts,
    Overdue,
    DeclaredStale,
    Unpushed,
    NeedsFinish,
}

/// The four groups a reader may head the ball with; `unknown` stands outside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    Moving,
    NeedsAPerson,
    Blocked,
    Parked,
    Unknown,
}

impl Ball {
    pub fn group(self) -> Group {
        match self {
            Ball::Agent | Ball::Ci => Group::Moving,
            Ball::Me | Ball::Reviewer => Group::NeedsAPerson,
            Ball::Author | Ball::Dependency | Ball::External => Group::Blocked,
            Ball::Date | Ball::Nobody => Group::Parked,
            Ball::Unknown => Group::Unknown,
        }
    }
}

fn token<T: Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// The old single-token state and its phrase.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Compat {
    pub state: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Derived {
    pub phase: Phase,
    pub ball: Ball,
    pub who: Vec<String>,
    pub until: Option<String>,
    pub flags: Vec<Flag>,
    pub group: Group,
    /// `phase · ball (who)  ⚠ flag, flag`.
    pub headline: String,
    /// One line naming the signals that decided it.
    pub reason: String,
    /// The suggested next action, or empty.
    pub next: String,
    /// Evidence that did not win the headline, anomalies and absent signals.
    pub notes: Vec<String>,
    pub compat: Compat,
}

impl Derived {
    /// The part the state directory's `workflow` envelope stores.
    pub fn position(&self) -> serde_json::Value {
        serde_json::json!({
            "phase": self.phase, "ball": self.ball, "who": self.who,
            "until": self.until, "flags": self.flags,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The derivation

struct Facts<'a> {
    i: &'a Inputs,
    review: bool,
    closed: bool,
    labeled: bool,
    keep_open: bool,
    no_pr: bool,
    verdict: &'a str,
    change_state: &'a str,
    number: Option<u64>,
    now: DateTime<Utc>,
}

impl<'a> Facts<'a> {
    fn new(i: &'a Inputs, now: DateTime<Utc>) -> Self {
        let has = |l: &str| i.tracker.labels.iter().any(|t| t == l);
        let verdict = match i.verdict.verdict.as_str() {
            v @ ("confirmed-ready"
            | "looks-done-unlabeled"
            | "label-state-mismatch"
            | "not-ready") => v,
            _ => "unknown",
        };
        let change_state = i.change.as_ref().map(|c| c.state.as_str()).unwrap_or("");
        Facts {
            i,
            review: i.kind.as_deref() == Some("review"),
            closed: i.tracker.status == "closed",
            labeled: has(READY),
            keep_open: has(KEEP_OPEN),
            no_pr: has(NO_PR),
            verdict,
            change_state,
            number: i.change.as_ref().and_then(|c| c.number),
            now,
        }
    }

    fn change(&self) -> Option<&ChangeState> {
        self.i.change.as_ref()
    }
    fn open_change(&self) -> bool {
        self.change_state == "open"
    }
    fn draft(&self) -> bool {
        self.open_change() && self.change().is_some_and(|c| c.draft)
    }
    fn failing(&self) -> &[String] {
        self.change()
            .map(|c| c.checks.failing.as_slice())
            .unwrap_or(&[])
    }
    fn pending(&self) -> &[String] {
        self.change()
            .map(|c| c.checks.pending.as_slice())
            .unwrap_or(&[])
    }
    fn merged(&self) -> bool {
        self.i.git.merged == Tri::Yes || self.change_state == "merged"
    }
    fn declared(&self) -> Option<&str> {
        self.i.tracker.declared.as_ref().map(|d| d.state.as_str())
    }
    fn session_status(&self, want: &[&str]) -> bool {
        self.i
            .sessions
            .as_ref()
            .is_some_and(|s| s.iter().any(|x| want.contains(&x.status.as_str())))
    }
    fn driver(&self) -> Vec<String> {
        self.i
            .tracker
            .assignee
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect()
    }
    fn minutes_since(&self, t: Option<&str>) -> Option<i64> {
        t.and_then(crate::parse_time)
            .map(|t| (self.now - t).num_minutes())
    }
}

/// Derive one task's workflow state. `now` dates `needs-finish`, `overdue` and `stalled`.
pub fn derive(i: &Inputs, now: DateTime<Utc>) -> Derived {
    let f = Facts::new(i, now);
    let compat = compat(&f);
    let mut notes = compat.notes.clone();
    let (phase, mut ball, mut who, mut until, mut flags) = if f.review {
        review_position(&f)
    } else {
        task_position(&f, &mut notes)
    };

    // A declared parking state sets the ball in any open phase. A fact outranks it: a working
    // session (which contradicts it), an open blocker, and an unreadable signal, which a claim
    // must not turn into a confident answer.
    let open_phase = !matches!(phase, Phase::Done | Phase::Dropped);
    if let (true, Some(d)) = (open_phase, i.tracker.declared.as_ref()) {
        let parked = match d.state.as_str() {
            "blocked" => Some((
                Ball::External,
                d.on.iter().cloned().collect(),
                d.until.clone(),
            )),
            "paused" => Some((Ball::Nobody, vec![], None)),
            // The user has something to do in the world: theirs in any open phase.
            "waiting-on-action" => Some((Ball::Me, f.driver(), None)),
            "waiting-until" => Some((Ball::Date, vec![], d.until.clone())),
            _ => None,
        };
        if let Some((b, w, u)) = parked {
            match ball {
                _ if f.review && b != Ball::Me && author_acted(&f) => {
                    flags.push(Flag::DeclaredStale);
                    notes.push(format!(
                        "declared {} but the author has acted since our review",
                        d.state
                    ));
                }
                Ball::Agent => {
                    flags.push(Flag::DeclaredStale);
                    notes.push(format!(
                        "declared {} but a session is working on it",
                        d.state
                    ));
                }
                Ball::Dependency | Ball::Unknown => {}
                _ => {
                    ball = b;
                    who = w;
                    until = u;
                }
            }
        }
        if matches!(d.state.as_str(), "blocked" | "waiting-until")
            && let Some(day) = d
                .until
                .as_deref()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            && day < now.date_naive()
        {
            flags.push(Flag::Overdue);
            notes.push(format!("overdue: declared {} until {day}", d.state));
        }
    }

    declared_stale(&f, phase, &mut flags, &mut notes);

    if f.verdict == "label-state-mismatch" {
        flags.push(Flag::DeclaredStale);
    }
    if f.session_status(&["dead"]) {
        flags.push(Flag::SessionDead);
    }
    if ball == Ball::Agent {
        let none_live = i.sessions.as_ref().is_some_and(|s| {
            !s.iter().any(|x| {
                matches!(
                    x.status.as_str(),
                    "working" | "idle" | "needs_input" | "needs_permission"
                )
            })
        });
        let quiet = f
            .minutes_since(i.last_activity.as_deref())
            .is_some_and(|m| m >= STALLED_HOURS * 60);
        if none_live || quiet {
            flags.push(Flag::Stalled);
        }
    }
    if i.git.unpushed == Tri::Yes {
        flags.push(Flag::Unpushed);
    }
    flags.sort();
    flags.dedup();

    let headline = headline(phase, ball, &who, until.as_deref(), &flags);
    Derived {
        phase,
        ball,
        who,
        until,
        flags,
        group: ball.group(),
        headline,
        reason: compat.reason,
        next: compat.next,
        notes,
        compat: Compat {
            label: compat.label,
            state: compat.state,
        },
    }
}

type Position = (Phase, Ball, Vec<String>, Option<String>, Vec<Flag>);

fn task_position(f: &Facts, notes: &mut Vec<String>) -> Position {
    let i = f.i;
    let g = &i.git;
    let mut flags = vec![];
    let outstanding = g.has_work == Tri::Yes || g.dirty == Tri::Yes || f.open_change();
    let confirmed = f.verdict == "confirmed-ready";
    let unreadable = f.verdict == "unknown" && f.labeled;

    let needs_finish = |flags: &mut Vec<Flag>| {
        let at = f.change().and_then(|c| c.merged_at.as_deref());
        if f.minutes_since(at)
            .is_none_or(|m| m >= NEEDS_FINISH_GRACE_MINUTES)
        {
            flags.push(Flag::NeedsFinish);
        }
    };

    // 1. The tracker says closed, or cleanup's verdict says finished.
    if confirmed || (f.closed && (f.merged() || f.no_pr || !outstanding)) {
        let mut ball = Ball::Nobody;
        if f.merged() && !f.labeled && !confirmed {
            ball = Ball::Me;
            needs_finish(&mut flags);
        }
        return (Phase::Done, ball, vec![], None, flags);
    }
    if f.closed && !f.open_change() {
        notes.push("closed with work that never landed: read as dropped".into());
        return (Phase::Dropped, Ball::Nobody, vec![], None, flags);
    }

    // 2. Landed: merged, or declared to produce no change.
    if f.merged() || f.no_pr {
        needs_finish(&mut flags);
        return (Phase::Landed, Ball::Me, f.driver(), None, flags);
    }

    let working = f.session_status(&["working"]);
    let waiting =
        f.session_status(&["needs_input", "needs_permission"]) || i.tracker.open_decisions > 0;

    // 3. A non-draft change is open.
    if f.open_change() && !f.draft() {
        let c = f.change().expect("open change");
        if c.mergeable.as_deref() == Some("no") {
            flags.push(Flag::Conflicts);
        }
        if !c.checks.failing.is_empty() {
            flags.push(Flag::CiFailing);
            return (Phase::InReview, Ball::Me, f.driver(), None, flags);
        }
        if !c.checks.pending.is_empty() {
            return (Phase::InReview, Ball::Ci, vec![], None, flags);
        }
        return match c.review_decision.as_deref().unwrap_or("") {
            "changes_requested" if working => (Phase::Active, Ball::Agent, vec![], None, flags),
            "changes_requested" | "approved" => {
                (Phase::InReview, Ball::Me, f.driver(), None, flags)
            }
            "review_required" => (
                Phase::InReview,
                Ball::Reviewer,
                c.review_requests.clone(),
                None,
                flags,
            ),
            _ if !c.review_requests.is_empty() => (
                Phase::InReview,
                Ball::Reviewer,
                c.review_requests.clone(),
                None,
                flags,
            ),
            _ => (Phase::InReview, Ball::Me, f.driver(), None, flags),
        };
    }

    // 4/5. Active when anything exists on a branch, else queued.
    let started = g.branch == Tri::Yes
        || g.has_work != Tri::Unknown
        || g.dirty != Tri::Unknown
        || f.draft()
        || f.change_state == "closed";
    let phase = if started {
        Phase::Active
    } else {
        Phase::Queued
    };

    if unreadable {
        notes.push(
            "the ready-for-worktree-delete label could not be checked against cleanup-verdict.sh"
                .into(),
        );
        return (phase, Ball::Unknown, vec![], None, flags);
    }
    if f.change_state == "closed" {
        return (phase, Ball::Me, f.driver(), None, flags);
    }
    if working {
        return (phase, Ball::Agent, vec![], None, flags);
    }
    if waiting {
        return (phase, Ball::Me, f.driver(), None, flags);
    }
    if !i.tracker.blockers.is_empty() {
        return (
            phase,
            Ball::Dependency,
            i.tracker.blockers.clone(),
            None,
            flags,
        );
    }
    if let Some(d) = &i.tracker.declared {
        match d.state.as_str() {
            "working" => {
                return (
                    phase,
                    Ball::Agent,
                    d.on.iter().cloned().collect(),
                    None,
                    flags,
                );
            }
            "waiting-on-me" | "waiting-on-action" => {
                return (phase, Ball::Me, f.driver(), None, flags);
            }
            "waiting-on-review" => return (phase, Ball::Reviewer, vec![], None, flags),
            _ => {}
        }
    }
    // Nothing positive is known: the driver acts if git could be read at all.
    let known = match phase {
        Phase::Queued => g.branch == Tri::No || i.tracker.status != "unknown",
        _ => g.has_work != Tri::Unknown && g.dirty != Tri::Unknown,
    };
    if known {
        (phase, Ball::Me, f.driver(), None, flags)
    } else {
        (phase, Ball::Unknown, vec![], None, flags)
    }
}

fn review_position(f: &Facts) -> Position {
    let i = f.i;
    if f.verdict == "confirmed-ready" || f.closed {
        return (Phase::Done, Ball::Nobody, vec![], None, vec![]);
    }
    let ours = i.review.state.to_ascii_uppercase();
    let stands = matches!(
        ours.as_str(),
        "APPROVED" | "CHANGES_REQUESTED" | "COMMENTED"
    );
    if f.verdict == "unknown" && f.labeled {
        return (Phase::Reviewing, Ball::Unknown, vec![], None, vec![]);
    }
    if matches!(f.change_state, "merged" | "closed") {
        let phase = if stands {
            Phase::Reviewed
        } else {
            Phase::Reviewing
        };
        return (phase, Ball::Me, f.driver(), None, vec![]);
    }
    if i.review.pushed_since == Tri::Yes {
        return (Phase::Reviewing, Ball::Me, f.driver(), None, vec![]);
    }
    match ours.as_str() {
        "CHANGES_REQUESTED" => {
            let who = i
                .review
                .author
                .iter()
                .filter(|a| !a.is_empty())
                .cloned()
                .collect();
            (Phase::Reviewed, Ball::Author, who, None, vec![])
        }
        "APPROVED" | "COMMENTED" => (Phase::Reviewed, Ball::Nobody, vec![], None, vec![]),
        "NONE" | "DISMISSED" => (Phase::Reviewing, Ball::Me, f.driver(), None, vec![]),
        _ => (Phase::Reviewing, Ball::Unknown, vec![], None, vec![]),
    }
}

/// On a review task: the author pushed since our review, or their change merged or closed.
fn author_acted(f: &Facts) -> bool {
    f.i.review.pushed_since == Tri::Yes || matches!(f.change_state, "merged" | "closed")
}

/// The declared state contradicts the facts: the facts win the ball, and this flag says so.
fn declared_stale(f: &Facts, phase: Phase, flags: &mut Vec<Flag>, notes: &mut Vec<String>) {
    let Some(d) = f.declared() else { return };
    let approved = f
        .change()
        .and_then(|c| c.review_decision.as_deref())
        .is_some_and(|r| r == "approved");
    let stale = match d {
        "waiting-on-review" => {
            matches!(f.change_state, "merged" | "closed")
                || approved
                || matches!(phase, Phase::Landed | Phase::Done | Phase::Dropped)
        }
        "working" => matches!(phase, Phase::Landed | Phase::Done | Phase::Dropped),
        "done-pending-cleanup" => {
            matches!(phase, Phase::Queued | Phase::Active | Phase::InReview)
        }
        _ => false,
    };
    if stale {
        flags.push(Flag::DeclaredStale);
        notes.push(format!(
            "declared {d}, but the task is {}: the facts win",
            token(phase)
        ));
    }
}

fn headline(
    phase: Phase,
    ball: Ball,
    who: &[String],
    until: Option<&str>,
    flags: &[Flag],
) -> String {
    let mut s = format!("{} · {}", token(phase), token(ball));
    let mut paren: Vec<String> = who.to_vec();
    if let Some(u) = until {
        paren.push(format!("until {u}"));
    }
    if !paren.is_empty() {
        s.push_str(&format!(" ({})", paren.join(", ")));
    }
    if !flags.is_empty() {
        let f: Vec<String> = flags.iter().map(|f| token(*f)).collect();
        s.push_str(&format!("  ⚠ {}", f.join(", ")));
    }
    s
}

// ---------------------------------------------------------------------------------------------
// The compatibility rendering: scripts/task-state.sh's ladder, unchanged in meaning.

struct Legacy {
    state: String,
    label: String,
    reason: String,
    next: String,
    notes: Vec<String>,
}

fn compat(f: &Facts) -> Legacy {
    let i = f.i;
    let g = &i.git;
    let status = i.tracker.status.as_str();
    let pr_no = |pre: &str| f.number.map(|n| format!("{pre}#{n}")).unwrap_or_default();
    let unblocks = i.tracker.unblocks.join(", ");
    let blockers = i.tracker.blockers.join(", ");
    let mut notes: Vec<String> = vec![];
    let mut out: Option<(&str, String, String)> = None;

    let done_family = |why: &str, then: &str| -> (&'static str, String, String) {
        if f.keep_open || !unblocks.is_empty() {
            let reason = if f.keep_open && !unblocks.is_empty() {
                format!(
                    "{why}; the bead is open on purpose (keep-task-open) and unblocks {unblocks}"
                )
            } else if f.keep_open {
                format!(
                    "{why}; the bead is open on purpose (keep-task-open), so follow-up work is expected"
                )
            } else {
                format!("{why}; it unblocks {unblocks}, which live elsewhere")
            };
            let next = if !unblocks.is_empty() {
                format!("nothing to do here — the follow-up work is {unblocks}")
            } else {
                "nothing to do here — the deferred work stays tracked on this bead".into()
            };
            ("done-followups-elsewhere", reason, next)
        } else {
            ("done-awaiting-delete", why.into(), then.into())
        }
    };

    match f.verdict {
        "confirmed-ready" => {
            out = Some(done_family(
                "finished: labeled ready-for-worktree-delete and every cross-check agrees",
                "nothing to do here — a later home session's baton:cleanup-worktrees removes this worktree",
            ))
        }
        "label-state-mismatch" => {
            let r = if i.verdict.reason.is_empty() {
                "labeled ready but the cross-checks disagree"
            } else {
                i.verdict.reason.as_str()
            };
            notes.push(format!(
                "ANOMALY: {r} — baton:cleanup-worktrees will flag this worktree rather than remove it"
            ));
        }
        "unknown" => {
            if f.labeled {
                out = Some((
                    "unknown",
                    "the leaf is labeled ready-for-worktree-delete, but cleanup-verdict.sh could not be consulted, so whether it is genuinely finished is exactly what is unreadable".into(),
                    "check that the baton plugin is current (baton:doctor), then re-run".into(),
                ));
            } else {
                notes.push(
                    "cleanup-verdict.sh was not consulted; the finished states could not be evaluated"
                        .into(),
                );
            }
        }
        _ => {}
    }

    if out.is_none() && f.review {
        let rs = if i.review.state.is_empty() {
            "unknown"
        } else {
            i.review.state.as_str()
        };
        if f.closed {
            out = Some(done_family(
                "the review is closed, but no ready-for-worktree-delete label was ever applied",
                "run baton:finish to apply the cleanup signal, or leave it for baton:cleanup-worktrees to ask about",
            ));
        } else {
            let mut reason = format!("reviewing PR{}; our review: {rs}", pr_no(" "));
            let pr = f.change_state.to_ascii_uppercase();
            if !pr.is_empty() {
                reason.push_str(&format!("; the PR is {pr}"));
            }
            let next = match pr.as_str() {
                "MERGED" | "CLOSED" => format!("the PR is {pr} — run baton:finish to close the review"),
                _ => "carry on reviewing; run baton:finish whenever you are done with it, whatever the PR's state".into(),
            };
            out = Some(("reviewing", reason, next));
        }
        if g.unpushed == Tri::Yes {
            notes.push("commits of ours exist only in this worktree — baton:finish will ask what to do with them".into());
        }
        if g.dirty == Tri::Yes {
            notes.push(
                "uncommitted changes in the worktree — baton:finish will ask what to do with them"
                    .into(),
            );
        }
    }

    if out.is_none() {
        let failing = f.failing().join(", ");
        let pending = f.pending().join(", ");
        out = Some(if g.merged == Tri::Yes {
            let mut reason = format!(
                "the branch has landed{}, but no ready-for-worktree-delete label — baton:finish has not run",
                f.number.map(|n| format!(" (PR #{n})")).unwrap_or_default()
            );
            if f.closed {
                reason.push_str(
                    "; the bead is already closed, so only the cleanup signal is missing",
                );
            }
            (
                "merged-needs-finish",
                reason,
                "run baton:finish — it verifies the acceptance criteria, closes the leaf, and flags the worktree for cleanup".into(),
            )
        } else if f.closed && g.has_work != Tri::Yes && g.dirty != Tri::Yes && !f.open_change() {
            if f.labeled {
                done_family(
                    "the bead is closed and nothing is outstanding on this branch, and the worktree is flagged ready-for-worktree-delete",
                    "nothing to do here — baton:cleanup-worktrees will pick this worktree up",
                )
            } else {
                done_family(
                    "the bead is closed and nothing is outstanding on this branch, but no ready-for-worktree-delete label was ever applied",
                    "run baton:finish to apply the cleanup signal, or leave it for baton:cleanup-worktrees to ask about",
                )
            }
        } else if f.open_change() {
            if !failing.is_empty() {
                let mut reason = format!(
                    "PR{} is open and {} check(s) are FAILING: {failing}",
                    pr_no(" "),
                    f.failing().len()
                );
                if !pending.is_empty() {
                    reason.push_str(&format!(" (plus {} still running)", f.pending().len()));
                }
                (
                    "waiting-on-human",
                    reason,
                    "look at the failing checks (forge.sh checks-log <branch>), fix, and push — never merge over red".into(),
                )
            } else if !pending.is_empty() {
                (
                    "waiting-on-ci",
                    format!(
                        "PR{} is open and {} check(s) are still running: {pending}",
                        pr_no(" "),
                        f.pending().len()
                    ),
                    "wait for the checks; baton:finish once they are green (it waits by itself for an autonomous-safe leaf)".into(),
                )
            } else {
                (
                    "waiting-on-human",
                    format!("PR{} is open with no failing or pending checks", pr_no(" ")),
                    "review and merge the PR, then run baton:finish".into(),
                )
            }
        } else if f.change_state == "closed" {
            (
                "waiting-on-human",
                format!("PR{} was closed without merging", pr_no(" ")),
                "decide what happens to this branch — reopen the PR, open a new one, or abandon the worktree".into(),
            )
        } else if !blockers.is_empty() {
            let mut reason = format!("{} open blocker(s): {blockers}", i.tracker.blockers.len());
            if g.has_work == Tri::Yes {
                reason.push_str("; this branch already has commits of its own");
            }
            (
                "blocked",
                reason,
                format!(
                    "finish {blockers} first (each has its own worktree), or re-check whether the dependency still holds"
                ),
            )
        } else if g.has_work == Tri::Yes || g.dirty == Tri::Yes {
            let reason = match (g.has_work == Tri::Yes, g.dirty == Tri::Yes) {
                (true, true) => {
                    "commits on this branch that the base does not have, plus uncommitted changes; no PR yet"
                }
                (true, false) => "commits on this branch that the base does not have; no PR yet",
                _ => "uncommitted changes in the worktree; nothing committed yet",
            };
            (
                "in-progress",
                reason.into(),
                "keep going; run baton:pr once the acceptance criteria are met".into(),
            )
        } else if g.has_work == Tri::No && g.dirty == Tri::No && f.change_state.is_empty() {
            (
                "unstarted",
                "no commits of this branch's own, no PR, clean tree".into(),
                "run baton:resume to pick the task up and start on the acceptance criteria".into(),
            )
        } else {
            (
                "unknown",
                format!(
                    "not enough signal to decide (merged={}, has_work={}, dirty={}, pr_state={})",
                    token(g.merged),
                    token(g.has_work),
                    token(g.dirty),
                    if f.change_state.is_empty() {
                        "none".to_string()
                    } else {
                        f.change_state.to_ascii_uppercase()
                    }
                ),
                "re-run from inside the worktree; if git or the forge was unavailable, that is why"
                    .into(),
            )
        });
    }

    let (state, reason, next) = out.expect("a state");
    if !blockers.is_empty() && !matches!(state, "blocked" | "done-followups-elsewhere") {
        notes.push(format!(
            "{} open blocker(s) on this bead ({blockers}) — not what decides the state here, but still open",
            i.tracker.blockers.len()
        ));
    }
    if !unblocks.is_empty() && state != "done-followups-elsewhere" {
        notes.push(format!("finishing this unblocks {unblocks}"));
    }
    if !f.review
        && f.closed
        && !matches!(
            state,
            "done-awaiting-delete" | "done-followups-elsewhere" | "merged-needs-finish"
        )
    {
        notes.push(
            "the bead is CLOSED while the branch still has work outstanding — one of the two is wrong"
                .into(),
        );
    }
    if status == "unknown" {
        notes.push("the bead lookup FAILED — its status, labels and criteria are unknown, so everything above rests on git alone".into());
    }
    if !f.review && g.merged == Tri::Unknown && state != "unknown" {
        notes.push("the merge state could not be determined; this reads the branch as unmerged, which is the safe direction".into());
    }
    if f.keep_open && state != "done-followups-elsewhere" {
        notes.push("keep-task-open is set without a finished worktree — that label only means something alongside ready-for-worktree-delete".into());
    }

    let label = match state {
        "unstarted" => "unstarted".to_string(),
        "blocked" => "blocked".into(),
        "in-progress" => "in progress".into(),
        "waiting-on-ci" => "waiting on CI".into(),
        "waiting-on-human" => "waiting on the human".into(),
        "merged-needs-finish" => "merged, not finished".into(),
        "done-awaiting-delete" => "done, waiting on worktree delete".into(),
        "done-followups-elsewhere" => "done, follow-up work elsewhere".into(),
        "reviewing" => format!("reviewing{}", pr_no(" PR ")),
        _ => "unknown".into(),
    };
    Legacy {
        state: state.into(),
        label,
        reason,
        next,
        notes,
    }
}

// ---------------------------------------------------------------------------------------------
// Inputs from the state directory

/// The derivation's inputs, as far as a task file and its sessions show them, with when each
/// source was read. Git and cleanup's verdict are not in the file and stay unknown.
pub fn inputs_of(
    task: &crate::Task,
    sessions: &[crate::Session],
    alive: impl Fn(i64) -> bool,
) -> (serde_json::Value, serde_json::Value) {
    use serde_json::{Map, Value, json};
    let mut inputs = Map::new();
    let mut seen = Map::new();
    let review = task.kind == "review"
        || task
            .tracker
            .as_ref()
            .is_some_and(|t| t.has_label("pr-review"));
    inputs.insert(
        "kind".into(),
        json!(if review { "review" } else { task.kind.as_str() }),
    );
    if let Some(tr) = &task.tracker {
        let open = task
            .decisions
            .as_ref()
            .map(|d| d.items.iter().filter(|x| x.is_open()).count())
            .unwrap_or(0);
        let declared = tr
            .state
            .as_ref()
            .filter(|v| v.get("state").and_then(Value::as_str).is_some())
            .cloned()
            .unwrap_or(Value::Null);
        inputs.insert(
            "tracker".into(),
            json!({"status": tr.status, "labels": tr.labels, "assignee": tr.assignee,
                   "declared": declared, "open_decisions": open}),
        );
        seen.insert("tracker".into(), json!(tr.observed_at));
    }
    let entries = task.branches.as_ref().map(|b| &b.items[..]).unwrap_or(&[]);
    let change = entries
        .iter()
        .filter_map(|e| e.change.as_ref())
        .max_by_key(|c| c.is_open());
    if let Some(c) = change {
        let checks = c.checks.as_ref();
        inputs.insert(
            "change".into(),
            json!({"state": c.state, "number": c.number, "draft": c.draft,
                   "merged_at": c.merged_at, "mergeable": c.mergeable,
                   "checks": {"failing": checks.map(|k| &k.failing[..]).unwrap_or(&[]),
                              "pending": checks.map(|k| &k.pending[..]).unwrap_or(&[])},
                   "review_decision": c.review_decision, "review_requests": c.review_requests}),
        );
        seen.insert("change".into(), json!(c.observed_at));
    }
    let branch = if task.worktree.is_some() || !entries.is_empty() {
        "yes"
    } else {
        "unknown"
    };
    inputs.insert("git".into(), json!({"branch": branch}));
    let mine: Vec<Value> = sessions
        .iter()
        .filter(|s| s.leaf.as_deref() == Some(task.leaf.as_str()) && s.status != "ended")
        .map(|s| {
            let st = if s.dead(&alive) {
                "dead"
            } else {
                s.status.as_str()
            };
            json!({"status": st})
        })
        .collect();
    inputs.insert("sessions".into(), Value::Array(mine));
    if let Some(r) = &task.review {
        inputs.insert(
            "review".into(),
            json!({"state": r.state.as_deref().unwrap_or("unknown"),
                   "pushed_since": r.pushed_since.as_deref().unwrap_or("unknown"),
                   "author": r.author}),
        );
        seen.insert("review".into(), json!(r.observed_at));
    }
    inputs.insert("last_activity".into(), json!(task.last_activity.at));
    (Value::Object(inputs), Value::Object(seen))
}

/// Derive a task file's workflow state from what it and its sessions show, as the envelope the
/// file stores.
pub fn derive_task(
    task: &crate::Task,
    sessions: &[crate::Session],
    alive: impl Fn(i64) -> bool,
    now: DateTime<Utc>,
) -> crate::Workflow {
    let (inputs, observed_at) = inputs_of(task, sessions, alive);
    let i: Inputs = serde_json::from_value(inputs.clone()).unwrap_or_default();
    let d = derive(&i, now);
    crate::Workflow {
        phase: token(d.phase),
        ball: token(d.ball),
        who: d.who,
        until: d.until,
        flags: d.flags.into_iter().map(token).collect(),
        inputs,
        observed_at,
        derived_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        extra: Default::default(),
    }
}

#[cfg(test)]
mod tests;
