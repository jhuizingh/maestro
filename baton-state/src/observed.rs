//! The parts copied from the tracker and the forge (state.md, "Observed parts", "context.json",
//! the task file's `tracker`, `decisions` and `branches`).
//!
//! Each keeps the tracker's or forge seam's own field names and values, so nothing is translated
//! twice, and every part carries `observed_at`: when baton read the source. The `from_*`
//! constructors take the seam's JSON as it is (`tracker.sh get`, `decisions --all`,
//! `list-branches`, `whoami`; `forge.sh change-get`) and cap its text.

use crate::text;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// A list read from one source at one time: a task's decisions or branches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observed<T> {
    pub items: Vec<T>,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl<T> Observed<T> {
    pub fn new(items: Vec<T>, observed_at: &str) -> Self {
        Observed {
            items,
            observed_at: observed_at.into(),
            extra: Map::new(),
        }
    }
}

/// The task object `tracker.sh get` returns, without `id`, plus `observed_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackerTask {
    pub title: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub description: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub acceptance_criteria: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub notes: String,
    pub status: String,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "opt_nonempty")]
    pub assignee: Option<String>,
    #[serde(default, deserialize_with = "opt_nonempty")]
    pub parent: Option<String>,
    /// This task's id in an outside tracker that is the official record (tracker.md).
    #[serde(default, deserialize_with = "opt_nonempty")]
    pub external_ref: Option<String>,
    /// The local chain above this task, nearest first: parent, grandparent, …. Walked by the
    /// refresh, never by a backend (state.md, "tracker").
    #[serde(default, deserialize_with = "null_as_empty")]
    pub ancestors: Vec<Ancestor>,
    /// The walk stopped at a repeated id or at `MAX_DEPTH`, so `ancestors` is not the whole chain.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ancestors_truncated: bool,
    /// The external ref this task goes by: its own, else its nearest ancestor's.
    #[serde(default)]
    pub remote: Option<Remote>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub labels: Vec<String>,
    /// The declared state (declared-state.md); its fields pass through as the tracker gives them.
    #[serde(default)]
    pub state: Option<Value>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub close_reason: Option<String>,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One task above another in the local tree, as much of it as a reader shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ancestor {
    pub id: String,
    /// Null when the task could not be read: the walk stops there.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub external_ref: Option<String>,
}

/// The external ref a task goes by, and where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remote {
    #[serde(rename = "ref")]
    pub reference: String,
    /// The ancestor it is inherited from; null when the task carries it itself.
    #[serde(default)]
    pub from: Option<String>,
}

/// How far up the tree the walk goes before it gives up.
pub const MAX_DEPTH: usize = 16;

fn is_false(b: &bool) -> bool {
    !*b
}

impl TrackerTask {
    /// Fill `ancestors` and `remote` by walking `parent` through `known` (id → task). A parent
    /// `known` lacks ends the walk with an id-only entry.
    pub fn walk_ancestors(&mut self, leaf: &str, known: &dyn Fn(&str) -> Option<TrackerTask>) {
        let mut out: Vec<Ancestor> = Vec::new();
        let mut seen = vec![leaf.to_string()];
        let mut cur = self.parent.clone();
        self.ancestors_truncated = false;
        while let Some(id) = cur {
            if seen.contains(&id) || out.len() >= MAX_DEPTH {
                self.ancestors_truncated = true;
                break;
            }
            seen.push(id.clone());
            match known(&id) {
                Some(t) => {
                    cur = t.parent.clone();
                    out.push(Ancestor {
                        id,
                        title: Some(t.title),
                        kind: t.kind,
                        status: Some(t.status),
                        external_ref: t.external_ref,
                    });
                }
                None => {
                    out.push(Ancestor {
                        id,
                        title: None,
                        kind: None,
                        status: None,
                        external_ref: None,
                    });
                    cur = None;
                }
            }
        }
        self.ancestors = out;
        self.derive_remote();
    }

    /// `remote` from the task's own external ref, else its nearest ancestor's.
    pub fn derive_remote(&mut self) {
        self.remote = match &self.external_ref {
            Some(r) => Some(Remote {
                reference: r.clone(),
                from: None,
            }),
            None => self.ancestors.iter().find_map(|a| {
                a.external_ref.as_ref().map(|r| Remote {
                    reference: r.clone(),
                    from: Some(a.id.clone()),
                })
            }),
        };
    }

    /// A new read that did not walk the tree keeps the old walk while the parent is unchanged.
    pub fn keep_ancestry(mut self, old: Option<&TrackerTask>) -> Self {
        if let Some(o) = old.filter(|o| self.ancestors.is_empty() && o.parent == self.parent) {
            self.ancestors = o.ancestors.clone();
            self.ancestors_truncated = o.ancestors_truncated;
        }
        self.derive_remote();
        self
    }

    /// From a `tracker.sh get` (or `list`) task object, read at `observed_at`.
    pub fn from_get(task: &Value, observed_at: &str) -> Result<Self, String> {
        let Value::Object(m) = task else {
            return Err("a task object is a JSON object".into());
        };
        let mut m = m.clone();
        m.remove("id");
        m.insert("observed_at".into(), Value::String(observed_at.into()));
        text::cap_fields(&mut m, &["title", "description", "acceptance_criteria"]);
        text::tail_fields(&mut m, &["notes"]);
        let mut t: TrackerTask =
            serde_json::from_value(Value::Object(m)).map_err(|e| format!("task object: {e}"))?;
        t.derive_remote();
        Ok(t)
    }

    pub fn has_label(&self, l: &str) -> bool {
        self.labels.iter().any(|x| x == l)
    }

    /// Active by what the tracker alone says (state.md, "context.json"): not closed, and
    /// `in_progress`, or with a declared state, or labelled `needs-decision`. The rule's last
    /// arm, local work on this machine, is the task file's `worktree`, not the tracker's.
    pub fn active(&self) -> bool {
        self.status != "closed"
            && (self.status == "in_progress"
                || self.declared().is_some()
                || self.has_label("needs-decision"))
    }

    /// The declared state's name (`waiting-on-me`, `paused`, …), if one is declared.
    pub fn declared(&self) -> Option<&str> {
        self.state
            .as_ref()?
            .get("state")?
            .as_str()
            .filter(|s| !s.is_empty())
    }
}

/// One reply on a decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// `answer`, `question` or `response`.
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub via: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A decision's answer or pending question: `{text, at, by}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A decision object as `tracker.sh decisions` prints it (tracker.md, "Decision object").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub id: String,
    pub question: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub options: Vec<String>,
    #[serde(default)]
    pub recommendation: Option<String>,
    #[serde(default)]
    pub asked_at: Option<String>,
    #[serde(default)]
    pub asked_by: Option<String>,
    /// `open`, `answered` or `resolved`.
    pub status: String,
    #[serde(default)]
    pub answer: Option<Said>,
    #[serde(default)]
    pub answered_at: Option<String>,
    #[serde(default)]
    pub pending_question: Option<Said>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub replies: Vec<Reply>,
    #[serde(default)]
    pub resolved_at: Option<String>,
    #[serde(default)]
    pub resolved_by: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Decision {
    /// `decisions --all` output as the task file's `decisions` part, read at `observed_at`.
    pub fn observe(decisions: &Value, observed_at: &str) -> Result<Observed<Decision>, String> {
        let Value::Array(a) = decisions else {
            return Err("decisions is a JSON array".into());
        };
        let items = a
            .iter()
            .map(|d| {
                let mut d = d.clone();
                if let Value::Object(m) = &mut d {
                    text::cap_fields(m, &["question", "outcome"]);
                    for k in ["answer", "pending_question"] {
                        if let Some(Value::Object(s)) = m.get_mut(k) {
                            text::cap_fields(s, &["text"]);
                        }
                    }
                    if let Some(Value::Array(rs)) = m.get_mut("replies") {
                        for r in rs.iter_mut().filter_map(Value::as_object_mut) {
                            text::cap_fields(r, &["text"]);
                        }
                    }
                }
                serde_json::from_value(d).map_err(|e| format!("decision object: {e}"))
            })
            .collect::<Result<Vec<Decision>, String>>()?;
        Ok(Observed::new(items, observed_at))
    }

    pub fn is_open(&self) -> bool {
        self.status == "open"
    }
}

/// A change's checks, as the forge seam summarises them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checks {
    /// `passing`, `failing`, `pending` or `none`.
    pub state: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub failing: Vec<String>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub pending: Vec<String>,
    /// One per check, its latest run, oldest first (forge.md, `checks.runs`). Empty when the
    /// forge gave none.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub runs: Vec<Run>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One check's latest run: `state` `passing`, `failing` or `pending`; `url` its page, if any.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Whether a review task is waiting on you (state.md, the task file's `review`): `pending` is
/// `yes`, `no` or `unknown`, as `pr-review.sh rank` answers, with its reason, and the facts it
/// read: our latest review, whether the author pushed since it, and who the author is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub pending: String,
    #[serde(default)]
    pub why: Option<String>,
    /// Our latest submitted review's state, upper case, or `NONE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// `yes`, `no` or `unknown`: the change's head moved past our latest review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_since: Option<String>,
    /// The change's author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A change request as the forge last showed it (forge.md, "Change object"): identity, state,
/// checks and reviews, plus `observed_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedChange {
    pub forge: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
    /// `yes`, `no` or `unknown`.
    #[serde(default = "unknown")]
    pub mergeable: String,
    #[serde(default)]
    pub checks: Option<Checks>,
    #[serde(default)]
    pub review_decision: Option<String>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub review_requests: Vec<String>,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The change object's fields the task file keeps; the rest (head, base, latest reviews, edits)
/// are the forge's to answer when asked.
const CHANGE_KEPT: &[&str] = &[
    "forge",
    "repo",
    "number",
    "url",
    "state",
    "draft",
    "merged_at",
    "mergeable",
    "checks",
    "review_decision",
    "review_requests",
];

impl ObservedChange {
    /// From a `forge.sh change-get` change object, read at `observed_at`.
    pub fn from_change(change: &Value, observed_at: &str) -> Result<Self, String> {
        let Value::Object(m) = change else {
            return Err("a change object is a JSON object".into());
        };
        let mut kept: Map<String, Value> = CHANGE_KEPT
            .iter()
            .filter_map(|k| m.get(*k).map(|v| ((*k).to_string(), v.clone())))
            .collect();
        kept.insert("observed_at".into(), Value::String(observed_at.into()));
        serde_json::from_value(Value::Object(kept)).map_err(|e| format!("change object: {e}"))
    }

    pub fn is_open(&self) -> bool {
        self.state == "open"
    }
}

/// A branch entry as `tracker.sh list-branches` prints it (tracker.md, "Branch entry"), with
/// the change request on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BranchEntry {
    /// The member repo's name; null when the registry never recorded one (an entry from before
    /// `repo` was recorded, or an `update-branch` with no `record-branch` before it).
    #[serde(default, deserialize_with = "opt_text")]
    pub repo: Option<String>,
    pub branch: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub worktree: String,
    /// `open`, `pr-open`, `merged`, `no-change`, `abandoned` or `reviewed`.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub status: String,
    #[serde(default, deserialize_with = "opt_text")]
    pub created: Option<String>,
    #[serde(default, deserialize_with = "opt_text")]
    pub updated: Option<String>,
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub kind: Option<String>,
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub pr: Option<String>,
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub pr_url: Option<String>,
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub keep_task_open: Option<String>,
    /// What a parked task is waiting on.
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub waiting_on: Option<String>,
    /// The `YYYY-MM-DD` to look at a parked task again by.
    #[serde(
        default,
        deserialize_with = "opt_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub until: Option<String>,
    /// The forge's change request on this branch; null when there is none or it wasn't read.
    #[serde(default)]
    pub change: Option<ObservedChange>,
    /// `ready`, `no_pr_needed`, `review_state`, `previous_branches`, `revisions`, and anything
    /// newer, as the registry gives them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl BranchEntry {
    /// `list-branches` output as the task file's `branches` part, read at `observed_at`. Each
    /// entry's `change` starts null: the forge is read separately ([`BranchEntry::change`]).
    pub fn observe(entries: &Value, observed_at: &str) -> Result<Observed<BranchEntry>, String> {
        let Value::Array(a) = entries else {
            return Err("list-branches is a JSON array".into());
        };
        let items = a
            .iter()
            .map(|e| {
                let mut e = e.clone();
                if let Value::Object(m) = &mut e {
                    m.remove("change");
                    text::cap_fields(m, &["waiting_on"]);
                }
                serde_json::from_value(e).map_err(|e| format!("branch entry: {e}"))
            })
            .collect::<Result<Vec<BranchEntry>, String>>()?;
        Ok(Observed::new(inherit_repo(items), observed_at))
    }

    /// Parked: left open on purpose, waiting on `waiting_on` until `until`.
    pub fn parked(&self) -> bool {
        self.keep_task_open.as_deref() == Some("yes")
    }
}

/// An entry with no `repo` takes the repo of the task's other entries for the same branch, when
/// they name exactly one; otherwise it stays unknown. Never a reason to refuse the entry.
fn inherit_repo(mut items: Vec<BranchEntry>) -> Vec<BranchEntry> {
    let known: Vec<(String, String)> = items
        .iter()
        .filter_map(|e| e.repo.clone().map(|r| (e.branch.clone(), r)))
        .collect();
    for e in items.iter_mut().filter(|e| e.repo.is_none()) {
        let mut repos = known.iter().filter(|(b, _)| *b == e.branch).map(|(_, r)| r);
        if let Some(r) = repos.next()
            && repos.all(|x| x == r)
        {
            e.repo = Some(r.clone());
        }
    }
    items
}

/// `context.json` (state.md, "context.json").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub schema: u32,
    pub context: String,
    pub whoami: Option<Whoami>,
    pub tasks: Option<TaskList>,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Summary {
    pub fn new(context: &str, at: &str) -> Self {
        Summary {
            schema: crate::SCHEMA,
            context: context.into(),
            whoami: None,
            tasks: None,
            updated_at: at.into(),
            extra: Map::new(),
        }
    }
}

/// Who you are on the context's tracker, as `tracker.sh whoami` said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Whoami {
    /// Null when the tracker was asked and could not say.
    pub user: Option<String>,
    pub source: Option<String>,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Whoami {
    /// From `whoami`'s `{user, source}`, or `None` for "asked, could not say".
    pub fn from_whoami(who: Option<&Value>, observed_at: &str) -> Self {
        let get = |k: &str| {
            who.and_then(|w| w.get(k))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Whoami {
            user: get("user"),
            source: get("source"),
            observed_at: observed_at.into(),
            extra: Map::new(),
        }
    }
}

/// The context's observed task list: the active tasks and the counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskList {
    pub active: Vec<String>,
    pub counts: Counts,
    pub observed_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The counts a frontend shows (state.md, "context.json"). baton's, so every reader agrees.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    pub active: u64,
    pub backlog: u64,
    pub hidden: u64,
    pub state_unknown: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn unknown() -> String {
    "unknown".into()
}

fn null_as_empty<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn opt_nonempty<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| !s.trim().is_empty()))
}

/// A registry value: a string as written, a number as its text; empty and null are none.
fn opt_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const AT: &str = "2026-12-03T20:15:40Z";

    #[test]
    fn tracker_task_from_get() {
        let get = json!({
            "id": "wk-12.3", "title": "Export CSV", "description": null,
            "acceptance_criteria": "", "notes": format!("old{}new", "n".repeat(text::CAP)),
            "status": "in_progress", "priority": 2, "type": "task", "assignee": "",
            "labels": ["needs-decision"], "parent": "wk-12",
            "created_at": "2026-12-01T09:00:00Z", "updated_at": "2026-12-03T20:10:00Z",
            "closed_at": null, "close_reason": null,
            "state": {"state": "paused", "on": null, "until": null, "why": "later",
                      "next": null, "by": "Sam", "at": "2026-12-03T20:10:00Z"},
            "future": 1
        });
        let t = TrackerTask::from_get(&get, AT).unwrap();
        assert_eq!(t.title, "Export CSV");
        assert_eq!(t.description, "");
        assert_eq!(t.assignee, None, "an empty assignee is unassigned");
        assert_eq!(t.kind.as_deref(), Some("task"));
        assert_eq!(t.declared(), Some("paused"));
        assert!(t.has_label("needs-decision"));
        assert!(t.notes.ends_with("new"), "notes keep their end");
        assert_eq!(t.extra["notes_truncated"], true);
        let v = serde_json::to_value(&t).unwrap();
        assert!(v.get("id").is_none());
        assert_eq!(
            (v["type"].as_str(), v["future"].as_i64()),
            (Some("task"), Some(1))
        );
        assert_eq!(v["observed_at"], AT);
        assert_eq!(serde_json::from_value::<TrackerTask>(v).unwrap(), t);
        assert!(TrackerTask::from_get(&json!([]), AT).is_err());
        let active = |g: Value| TrackerTask::from_get(&g, AT).unwrap().active();
        assert!(active(json!({"title": "t", "status": "in_progress"})));
        assert!(active(
            json!({"title": "t", "status": "open", "labels": ["needs-decision"]})
        ));
        assert!(active(
            json!({"title": "t", "status": "open", "state": {"state": "paused"}})
        ));
        assert!(!active(
            json!({"title": "t", "status": "open", "labels": ["x"]})
        ));
        assert!(!active(
            json!({"title": "t", "status": "closed", "labels": ["needs-decision"],
                               "state": {"state": "done-pending-cleanup"}})
        ));
        assert!(
            TrackerTask::from_get(&json!({"status": "open"}), AT).is_err(),
            "no title"
        );
    }

    #[test]
    fn decisions_observed() {
        let d = json!([{
            "id": "d1", "question": "Which?", "options": ["a", "b"], "recommendation": "1",
            "asked_at": AT, "asked_by": "session", "status": "answered",
            "answer": {"text": "a", "at": AT, "by": "user"}, "answered_at": AT,
            "pending_question": null,
            "replies": [{"kind": "answer", "text": "a", "at": AT, "by": "user", "via": "fermata"}],
            "resolved_at": null, "resolved_by": null, "outcome": null, "updated_at": AT
        }]);
        let o = Decision::observe(&d, AT).unwrap();
        assert_eq!(o.items.len(), 1);
        assert!(!o.items[0].is_open());
        assert_eq!(o.items[0].answer.as_ref().unwrap().text, "a");
        assert_eq!(o.items[0].replies[0].via.as_deref(), Some("fermata"));
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["observed_at"], AT);
        assert_eq!(v["items"][0]["question"], "Which?");
        assert!(Decision::observe(&json!([]), AT).unwrap().items.is_empty());
        assert!(Decision::observe(&json!({}), AT).is_err());
    }

    #[test]
    fn branches_observed_and_a_change_attached() {
        let e = json!([{
            "repo": "widgets", "branch": "wk-1-x", "worktree": "/w", "status": "pr-open",
            "pr": 91, "created": AT, "updated": AT, "keep_task_open": "yes",
            "waiting_on": "a backup check", "until": "2026-12-10", "revisions": 3,
            "ready": "", "previous_branches": ["wk-1-old"]
        }]);
        let mut o = BranchEntry::observe(&e, AT).unwrap();
        let b = &o.items[0];
        assert_eq!(b.pr.as_deref(), Some("91"), "a number reads as its text");
        assert!(b.parked());
        assert_eq!(b.until.as_deref(), Some("2026-12-10"));
        assert!(b.change.is_none());
        assert_eq!(b.extra["revisions"], 3);

        let change = json!({
            "forge": "github", "repo": "acme/widgets", "number": 91, "url": "https://x/91",
            "title": "t", "state": "open", "draft": false, "merged_at": null, "mergeable": "yes",
            "head": {"ref": "wk-1-x"},
            "checks": {"state": "failing", "failing": ["test"], "pending": [],
                       "runs": [{"name": "test", "state": "failing", "url": null}]},
            "review_decision": "review_required", "review_requests": ["pat"],
            "latest_reviews": []
        });
        let c = ObservedChange::from_change(&change, "2026-12-03T20:15:42Z").unwrap();
        assert!(c.is_open());
        assert_eq!(c.checks.as_ref().unwrap().failing, ["test"]);
        let v = serde_json::to_value(&c).unwrap();
        for gone in ["title", "head", "latest_reviews"] {
            assert!(v.get(gone).is_none(), "{gone}");
        }
        assert_eq!(v["checks"]["runs"][0]["name"], "test", "runs are kept");
        o.items[0].change = Some(c);
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["items"][0]["change"]["number"], 91);
        assert_eq!(v["items"][0]["pr"], "91");
        assert!(
            v["items"][0].get("kind").is_none(),
            "an absent optional stays absent"
        );
        let back: Observed<BranchEntry> = serde_json::from_value(v).unwrap();
        assert_eq!(back, o);

        let bare =
            json!({"forge": "github", "repo": "r", "number": 1, "url": "u", "state": "merged"});
        let c = ObservedChange::from_change(&bare, AT).unwrap();
        assert_eq!(
            (c.mergeable.as_str(), c.checks.is_none()),
            ("unknown", true)
        );
    }

    #[test]
    fn summary_and_whoami() {
        let w = Whoami::from_whoami(Some(&json!({"user": "Sam", "source": "git"})), AT);
        assert_eq!(w.user.as_deref(), Some("Sam"));
        let none = Whoami::from_whoami(None, AT);
        assert_eq!((none.user, none.source), (None, None));
        let mut s = Summary::new("work", AT);
        s.whoami = Some(w);
        s.tasks = Some(TaskList {
            active: vec!["wk-1".into()],
            counts: Counts {
                active: 1,
                backlog: 4,
                ..Default::default()
            },
            observed_at: AT.into(),
            extra: Map::new(),
        });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["schema"], crate::SCHEMA);
        assert_eq!(v["tasks"]["counts"]["state_unknown"], 0);
        assert_eq!(serde_json::from_value::<Summary>(v).unwrap(), s);
    }
}
