//! `baton-hook state refresh`: the tracker owner's rebuild of a context's state files from what
//! the tracker and the forge show now (baton/references/state.md, "How baton writes it"). This is
//! how writes made on other machines, and by other tools, reach this machine's files.
//!
//! The reads are `scripts/state.sh refresh`'s, through the tracker and forge seams; this half
//! only decides and writes, so the active rule and the counts live in one place. Two steps, each
//! one JSON document on stdin and one on stdout:
//!
//! ```text
//! baton-hook state refresh --context C --plan    < {"list": [task, …]}
//!     → {"fetch": [leaf, …]}     the tasks to read in full: active by the tracker, or with
//!                                local work here (a task file with a `worktree`)
//! baton-hook state refresh --context C [--task L] < bundle
//!     → {"result": "refreshed", "tasks": n, "active": [leaf, …] | null, "dropped": [path, …],
//!        "problems": [{"leaf": "…", "part": "…", "error": "…"}, …]}
//! ```
//!
//! The bundle:
//!
//! ```json
//! {"whoami": {"user": "…", "source": "…"} | null,
//!  "list": [task, …],
//!  "ancestors": [task, …],
//!  "tasks": [{"leaf": "…", "get": task | null, "decisions": [decision, …] | null,
//!             "branches": [entry, …] | null,
//!             "review": {"pending": "yes"|"no"|"unknown", "why": "…"|null,
//!                        "state": "…", "pushed_since": "yes"|"no"|"unknown", "author": "…"} | null,
//!             "changes": [{"repo": "…", "branch": "…", "change": change | null}]}]}
//! ```
//!
//! `ancestors` are tasks above a written task that `list` lacks (closed ones, or every one with
//! `--task`): the shell half reads them so each tracker part's `ancestors` can be walked here.
//!
//! A part that is `null` or missing was not read (the read failed, or was not asked for), and
//! keeps what the file had. `review` is `pr-review.sh rank`'s verdict for a `pr-review` task,
//! written whole as the task's `review` part. Every task written then has its `workflow`
//! derived again from its file and its sessions. In `changes`, `"change": null` means the forge was asked and has no
//! change request on that branch; a branch not listed keeps the change it had. `whoami: null`
//! means the tracker was asked and could not say; a missing `whoami` keeps the file's.
//!
//! With `--task`, only that task's file is written: created if the tracker shows it active,
//! otherwise updated only if it exists. Without it, `list` (`tracker.sh list --status active`)
//! is required, and `context.json` is rewritten: the active list, the counts and `whoami`; the
//! task files that stopped being active and have no local work are deleted.

use baton_state::{
    BranchEntry, Counts, Decision, ObservedChange, Review, Session, Store, Summary, Task, TaskList,
    TrackerTask, Whoami, read,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// `--plan`: which tasks the shell half should read in full.
pub fn plan(store: &Store, input: &Value) -> Result<Value, String> {
    let list = list(input)?.ok_or("--plan needs the task list (\"list\")")?;
    let now = store.now();
    let mut fetch: Vec<String> = Vec::new();
    for t in &list {
        let Ok((id, tr)) = listed(t, &now)
            .inspect_err(|e| eprintln!("baton-hook state refresh: list: {e} (skipped)"))
        else {
            continue;
        };
        if tr.active() {
            fetch.push(id);
        }
    }
    for leaf in local_work(store) {
        if !fetch.contains(&leaf) {
            fetch.push(leaf);
        }
    }
    Ok(json!({"fetch": fetch}))
}

/// The bundle written: each task's parts, then (without `--task`) the summary.
pub fn apply(store: &Store, input: &Value, only: Option<&str>) -> Result<Value, String> {
    let now = store.now();
    let list = list(input)?;
    if only.is_none() && list.is_none() {
        return Err("a full refresh needs the task list (\"list\")".into());
    }
    let tasks = match input.get("tasks") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err("\"tasks\" is an array".into()),
    };
    // The tracker's view of every task: the list, then each full read over it.
    // One task's bad part never stops the rest: it is skipped (the file keeps what it had),
    // reported on stderr and listed in `problems`.
    let mut problems: Vec<Value> = Vec::new();
    let mut seen: HashMap<String, TrackerTask> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for t in list.iter().flatten() {
        match listed(t, &now) {
            Ok((id, tr)) => {
                order.push(id.clone());
                seen.insert(id, tr);
            }
            Err(e) => {
                let id = t.get("id").and_then(Value::as_str).unwrap_or("?");
                problem(&mut problems, id, "list", e);
            }
        }
    }
    // Tasks above the written ones that the list lacks; used only to walk the tree.
    let mut above: HashMap<String, TrackerTask> = HashMap::new();
    if let Some(Value::Array(a)) = input.get("ancestors") {
        for t in a {
            if let Ok((id, tr)) = listed(t, &now) {
                above.insert(id, tr);
            }
        }
    }
    let sessions: Vec<Session> = store
        .sessions()
        .into_iter()
        .filter_map(|(_, s)| s.ok())
        .collect();
    let mut written = 0;
    for t in &tasks {
        let Some(leaf) = t
            .get("leaf")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            problem(
                &mut problems,
                "?",
                "leaf",
                "a bundle task has no \"leaf\"".into(),
            );
            continue;
        };
        if only.is_some_and(|o| o != leaf) {
            return Err(format!(
                "--task {} was given, but the bundle has {leaf}",
                only.unwrap()
            ));
        }
        let tracker = keep(
            &mut problems,
            leaf,
            "get",
            match t.get("get") {
                None | Some(Value::Null) => Ok(None),
                Some(g) => TrackerTask::from_get(g, &now).map(Some),
            },
        );
        if let Some(tr) = &tracker {
            seen.insert(leaf.to_string(), tr.clone());
        }
        let tracker = tracker.map(|mut tr| {
            tr.walk_ancestors(leaf, &|id: &str| {
                seen.get(id).or_else(|| above.get(id)).cloned()
            });
            tr
        });
        let decisions = keep(
            &mut problems,
            leaf,
            "decisions",
            match t.get("decisions") {
                None | Some(Value::Null) => Ok(None),
                Some(d) => Decision::observe(d, &now).map(Some),
            },
        );
        let branches = keep(
            &mut problems,
            leaf,
            "branches",
            match t.get("branches") {
                None | Some(Value::Null) => Ok(None),
                Some(b) => BranchEntry::observe(b, &now).map(Some),
            },
        );
        let review = keep(
            &mut problems,
            leaf,
            "review",
            match t.get("review") {
                None | Some(Value::Null) => Ok(None),
                Some(r) => review(r, &now).map(Some),
            },
        );
        let changes =
            keep(&mut problems, leaf, "changes", changes(t, &now).map(Some)).unwrap_or_default();
        let active = seen.get(leaf).is_some_and(TrackerTask::active);
        let w = store.update_task(leaf, active, |f| {
            if let Some(tr) = tracker {
                f.tracker = Some(tr);
            }
            if let Some(d) = decisions {
                f.decisions = Some(d);
            }
            if let Some(r) = review {
                f.review = Some(r);
            }
            if let Some(mut b) = branches {
                // The forge is read separately: a branch keeps the change it had.
                let old = f.branches.as_ref().map(|o| &o.items[..]).unwrap_or(&[]);
                for e in &mut b.items {
                    e.change = old
                        .iter()
                        .find(|x| x.repo == e.repo && x.branch == e.branch)
                        .and_then(|x| x.change.clone());
                }
                f.branches = Some(b);
            }
            if let Some(b) = f.branches.as_mut() {
                for e in &mut b.items {
                    if let Some(c) = change_for(&changes, e) {
                        e.change = c.clone();
                    }
                }
            }
        });
        match w {
            Ok(w) if w.wrote() => written += 1,
            Ok(_) => {}
            Err(e) => problem(&mut problems, leaf, "write", e.to_string()),
        }
        if let Err(e) = rederive(store, leaf, &sessions) {
            problem(&mut problems, leaf, "workflow", e);
        }
    }
    if only.is_some() {
        return Ok(
            json!({"result": "refreshed", "tasks": written, "active": null, "dropped": [],
                         "problems": problems}),
        );
    }

    // The summary: who you are, the active list, the counts.
    let files: HashMap<String, Task> = read::snapshots::<Task>(&store.dir().join("tasks"))
        .into_iter()
        .filter_map(|(_, t)| t.ok())
        .map(|t| (t.leaf.clone(), t))
        .collect();
    let mut active: Vec<String> = order
        .iter()
        .filter(|id| seen.get(*id).is_some_and(TrackerTask::active))
        .cloned()
        .collect();
    let mut local: Vec<&Task> = files
        .values()
        .filter(|t| t.worktree.is_some() && !active.contains(&t.leaf))
        .filter(|t| {
            let tr = seen.get(&t.leaf).or(t.tracker.as_ref());
            tr.is_none_or(|tr| tr.status != "closed")
        })
        .collect();
    local.sort_by(|a, b| a.leaf.cmp(&b.leaf));
    active.extend(local.into_iter().map(|t| t.leaf.clone()));

    let whoami = input
        .get("whoami")
        .map(|w| Whoami::from_whoami(Some(w).filter(|w| !w.is_null()), &now));
    let user = whoami
        .as_ref()
        .map(|w| w.user.clone())
        .unwrap_or_else(|| {
            read::snapshot::<Summary>(&store.summary_path())
                .ok()
                .and_then(|s| s.whoami)
                .and_then(|w| w.user)
        })
        .map(|u| norm(&u))
        .filter(|u| !u.is_empty());
    let live: HashSet<String> = store
        .sessions()
        .into_iter()
        .filter_map(|(_, s)| s.ok())
        .filter(|s| s.status != "ended" && !s.dead(baton_state::pid_alive))
        .filter_map(|s| s.leaf)
        .collect();
    let set: HashSet<&String> = active.iter().collect();
    let backlog = order
        .iter()
        .filter(|id| !set.contains(id))
        .filter(|id| seen.get(*id).is_some_and(|t| t.status != "closed"))
        .count() as u64;
    let hidden = match &user {
        None => 0,
        Some(u) => active
            .iter()
            .filter(|id| {
                seen.get(*id)
                    .or_else(|| files.get(*id).and_then(|f| f.tracker.as_ref()))
                    .and_then(|t| t.assignee.as_deref())
                    .map(norm)
                    .is_some_and(|a| !a.is_empty() && &a != u)
            })
            .count() as u64,
    };
    let state_unknown = active
        .iter()
        .filter(|id| {
            let tr = seen
                .get(*id)
                .or_else(|| files.get(*id).and_then(|f| f.tracker.as_ref()));
            let branches = files
                .get(*id)
                .and_then(|f| f.branches.as_ref())
                .map(|b| &b.items[..])
                .unwrap_or(&[]);
            let declared = tr.is_some_and(|t| t.declared().is_some());
            let open_change = branches
                .iter()
                .any(|b| b.change.as_ref().is_some_and(ObservedChange::is_open));
            let parked = branches.iter().any(BranchEntry::parked)
                || tr.is_some_and(|t| t.has_label("ready-for-worktree-delete"));
            !declared && !live.contains(*id) && !open_change && !parked
        })
        .count() as u64;
    let list = TaskList {
        counts: Counts {
            active: active.len() as u64,
            backlog,
            hidden,
            state_unknown,
            extra: Default::default(),
        },
        active: active.clone(),
        observed_at: now.clone(),
        extra: Default::default(),
    };
    store
        .update_summary(|s| {
            if let Some(w) = whoami {
                s.whoami = Some(w);
            }
            s.tasks = Some(list);
        })
        .map_err(|e| e.to_string())?;
    let dropped = store.drop_inactive(&active).map_err(|e| e.to_string())?;
    Ok(json!({
        "result": "refreshed", "tasks": written, "active": active,
        "dropped": dropped.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "problems": problems,
    }))
}

/// Derive a task's workflow state from its file as now written, and store it when its position
/// or inputs changed.
fn rederive(store: &Store, leaf: &str, sessions: &[Session]) -> Result<(), String> {
    let Ok(task) = read::snapshot::<Task>(&store.task_path(leaf)) else {
        return Ok(());
    };
    let now = baton_state::parse_time(&store.now()).ok_or("the clock gave no time")?;
    let wf = baton_state::workflow::derive_task(&task, sessions, baton_state::pid_alive, now);
    let same = task
        .workflow
        .as_ref()
        .is_some_and(|o| o.position() == wf.position() && o.inputs == wf.inputs);
    if !same {
        store
            .set_workflow(leaf, wf, "refresh", "refresh", None)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Report one task's bad part: on stderr, and in the result's `problems`.
fn problem(problems: &mut Vec<Value>, leaf: &str, part: &str, e: String) {
    eprintln!("baton-hook state refresh: {leaf}: {part}: {e}");
    problems.push(json!({"leaf": leaf, "part": part, "error": e}));
}

/// A part as read, or `None` (keep what the file had) with the reason reported.
fn keep<T>(
    problems: &mut Vec<Value>,
    leaf: &str,
    part: &str,
    r: Result<Option<T>, String>,
) -> Option<T> {
    r.unwrap_or_else(|e| {
        problem(problems, leaf, part, e);
        None
    })
}

/// The leaves with local work on this machine: a task file with a `worktree`.
fn local_work(store: &Store) -> Vec<String> {
    let mut v: Vec<String> = read::snapshots::<Task>(&store.dir().join("tasks"))
        .into_iter()
        .filter_map(|(_, t)| t.ok())
        .filter(|t| t.worktree.is_some())
        .map(|t| t.leaf)
        .collect();
    v.sort();
    v
}

fn list(input: &Value) -> Result<Option<Vec<Value>>, String> {
    match input.get("list") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => Ok(Some(a.clone())),
        Some(_) => Err("\"list\" is an array of task objects".into()),
    }
}

/// One `list` entry: its id and the tracker part it makes.
fn listed(t: &Value, now: &str) -> Result<(String, TrackerTask), String> {
    let id = t
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("a listed task has no \"id\"")?
        .to_string();
    let tr = TrackerTask::from_get(t, now).map_err(|e| format!("{id}: {e}"))?;
    Ok((id, tr))
}

/// A task's `review` verdict: `pending` is `yes`, `no` or `unknown`; `why` its reason, if any.
fn review(v: &Value, now: &str) -> Result<Review, String> {
    let pending = v
        .get("pending")
        .and_then(Value::as_str)
        .filter(|p| matches!(*p, "yes" | "no" | "unknown"))
        .ok_or("review.pending is yes, no or unknown")?;
    let why = match v.get("why") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err("review.why is a string".into()),
    };
    let fact = |k: &str| -> Result<Option<String>, String> {
        match v.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
            Some(Value::String(_)) => Ok(None),
            Some(_) => Err(format!("review.{k} is a string")),
        }
    };
    let pushed_since = fact("pushed_since")?;
    if pushed_since
        .as_deref()
        .is_some_and(|p| !matches!(p, "yes" | "no" | "unknown"))
    {
        return Err("review.pushed_since is yes, no or unknown".into());
    }
    Ok(Review {
        pending: pending.into(),
        why,
        state: fact("state")?.map(|s| s.to_ascii_uppercase()),
        pushed_since,
        author: fact("author")?,
        observed_at: now.into(),
        extra: Default::default(),
    })
}

type Changes = HashMap<(String, String), Option<ObservedChange>>;

/// What the forge said for an entry's branch. The shell half keys a repo-less entry by `""`, so
/// an entry whose repo was inherited falls back to that key.
fn change_for<'a>(changes: &'a Changes, e: &BranchEntry) -> Option<&'a Option<ObservedChange>> {
    let repo = e.repo.clone().unwrap_or_default();
    changes
        .get(&(repo, e.branch.clone()))
        .or_else(|| changes.get(&(String::new(), e.branch.clone())))
}

/// A task's `changes`: what the forge said for each branch it was asked about.
fn changes(t: &Value, now: &str) -> Result<Changes, String> {
    let mut out = HashMap::new();
    let items = match t.get("changes") {
        None | Some(Value::Null) => return Ok(out),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("\"changes\" is an array".into()),
    };
    for c in items {
        let field = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let change = match c.get("change") {
            None => continue,
            Some(Value::Null) => None,
            Some(v) => Some(ObservedChange::from_change(v, now)?),
        };
        out.insert((field("repo"), field("branch")), change);
    }
    Ok(out)
}

/// Names compared as `sweep-check.sh` compares them: trimmed, case ignored.
fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: &str = "2026-12-04T10:00:00Z";

    fn store(tag: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("baton-refresh-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Store::new(&dir, "wk")
            .unwrap()
            .with_clock(|| baton_state::parse_time(T0).unwrap());
        (s, dir)
    }

    fn task(store: &Store, leaf: &str) -> Option<Task> {
        read::snapshot(&store.task_path(leaf)).ok()
    }

    fn list() -> Value {
        json!([
            {"id": "wk-1", "title": "Mine, working", "status": "in_progress", "assignee": "Sam Lee"},
            {"id": "wk-2", "title": "Theirs, parked", "status": "open", "assignee": "pat",
             "state": {"state": "paused"}},
            {"id": "wk-3", "title": "Asks", "status": "open", "labels": ["needs-decision"]},
            {"id": "wk-4", "title": "Backlog", "status": "open"},
            {"id": "wk-5", "title": "Blocked backlog", "status": "blocked"}
        ])
    }

    #[test]
    fn plans_the_active_and_the_local() {
        let (s, dir) = store("plan");
        s.update_task("wk-9", true, |t| t.worktree = Some("/wt/wk-9".into()))
            .unwrap();
        s.update_task("wk-8", true, |_| {}).unwrap();
        let p = plan(&s, &json!({"list": list()})).unwrap();
        assert_eq!(p, json!({"fetch": ["wk-1", "wk-2", "wk-3", "wk-9"]}));
        assert!(plan(&s, &json!({})).is_err());
        let bad = json!({"list": [{"title": "no id"}, list()[0]]});
        assert_eq!(
            plan(&s, &bad).unwrap()["fetch"][0],
            "wk-1",
            "a bad entry is skipped"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_full_refresh_writes_tasks_summary_and_drops() {
        let (s, dir) = store("full");
        // Local work on a task the tracker has since closed: kept, not active.
        s.update_task("wk-9", true, |t| t.worktree = Some("/wt/wk-9".into()))
            .unwrap();
        // A task file left from when wk-6 was active: dropped.
        s.update_task("wk-6", true, |_| {}).unwrap();
        // A live session on wk-1.
        s.update_session("sess", true, |x| {
            x.role = "worker".into();
            x.leaf = Some("wk-1".into());
            x.status = "working".into();
        })
        .unwrap();
        let bundle = json!({
            "whoami": {"user": "sam lee ", "source": "git user.name"},
            "list": list(),
            "tasks": [
                {"leaf": "wk-1", "get": list()[0],
                 "decisions": [], "branches": [
                    {"repo": "widgets", "branch": "wk-1-x", "worktree": "/wt/wk-1", "status": "pr-open", "pr": "7"}],
                 "changes": [{"repo": "widgets", "branch": "wk-1-x", "change":
                    {"forge": "github", "repo": "acme/widgets", "number": 7, "url": "u", "state": "open",
                     "draft": false, "merged_at": null, "mergeable": "yes",
                     "checks": {"state": "failing", "failing": ["test"], "pending": [], "runs": []},
                     "review_decision": "review_required", "review_requests": [], "head": "abc"}}]},
                {"leaf": "wk-2", "get": list()[1], "decisions": null, "branches": []},
                {"leaf": "wk-3", "get": list()[2],
                 "decisions": [{"id": "d1", "question": "Which?", "options": ["a", "b"], "status": "open"}],
                 "branches": null},
                {"leaf": "wk-9", "get": {"id": "wk-9", "title": "Done", "status": "closed"}}
            ]
        });
        let out = apply(&s, &bundle, None).unwrap();
        assert_eq!(out["active"], json!(["wk-1", "wk-2", "wk-3"]));
        let sum: Summary = read::snapshot(&s.summary_path()).unwrap();
        let tl = sum.tasks.unwrap();
        assert_eq!(
            (
                tl.counts.active,
                tl.counts.backlog,
                tl.counts.hidden,
                tl.counts.state_unknown
            ),
            (3, 2, 1, 1),
            "backlog wk-4 and wk-5; hidden wk-2 (pat); unknown wk-3 (nothing places it)"
        );
        assert_eq!(tl.observed_at, T0);
        assert_eq!(sum.whoami.unwrap().user.as_deref(), Some("sam lee "));
        let t1 = task(&s, "wk-1").unwrap();
        let ch = t1.branches.unwrap().items[0].change.clone().unwrap();
        assert_eq!(
            (ch.number, ch.checks.unwrap().failing),
            (7, vec!["test".to_string()])
        );
        assert!(ch.extra.get("head").is_none(), "only the kept fields");
        assert_eq!(t1.decisions.unwrap().items.len(), 0);
        assert!(
            task(&s, "wk-2").unwrap().decisions.is_none(),
            "not read: still null"
        );
        assert_eq!(
            task(&s, "wk-3").unwrap().decisions.unwrap().items[0].id,
            "d1"
        );
        assert_eq!(task(&s, "wk-9").unwrap().tracker.unwrap().status, "closed");
        assert!(
            task(&s, "wk-6").is_none(),
            "no longer active, no local work"
        );
        assert!(task(&s, "wk-4").is_none(), "backlog has no file");
        assert_eq!(out["dropped"].as_array().unwrap().len(), 1);

        // The next refresh: the forge was not asked, the registry moved on. The change is kept;
        // whoami missing keeps the file's; a failed get keeps the tracker part.
        let again = json!({
            "list": list(),
            "tasks": [{"leaf": "wk-1", "get": null, "branches": [
                {"repo": "widgets", "branch": "wk-1-x", "worktree": "/wt/wk-1", "status": "pr-open", "pr": "7"},
                {"repo": "widgets", "branch": "wk-1-y", "worktree": "/wt/wk-1b", "status": "open"}]}]
        });
        apply(&s, &again, None).unwrap();
        let t1 = task(&s, "wk-1").unwrap();
        let items = t1.branches.unwrap().items;
        assert_eq!(items[0].change.as_ref().unwrap().number, 7);
        assert!(items[1].change.is_none());
        assert_eq!(t1.tracker.unwrap().title, "Mine, working");
        let sum: Summary = read::snapshot(&s.summary_path()).unwrap();
        assert_eq!(sum.whoami.unwrap().source.as_deref(), Some("git user.name"));
        // The forge says there is no change request any more.
        let gone = json!({"tasks": [{"leaf": "wk-1",
            "changes": [{"repo": "widgets", "branch": "wk-1-x", "change": null}]}]});
        apply(&s, &gone, Some("wk-1")).unwrap();
        assert!(
            task(&s, "wk-1").unwrap().branches.unwrap().items[0]
                .change
                .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_review_blocked_on_its_author_derives_the_blocked_group() {
        let (s, dir) = store("review-blocked");
        s.update_session("sess", true, |x| {
            x.leaf = Some("wk-1".into());
            x.role = "worker".into();
            x.status = "needs_input".into();
        })
        .unwrap();
        let get = |state: Value| {
            json!({"id": "wk-1", "title": "R", "status": "in_progress",
                   "labels": ["pr-review"], "state": state})
        };
        let bundle = |state: Value, review: Value| json!({"tasks": [{"leaf": "wk-1", "get": get(state), "review": review}]});
        let reviewed = json!({"pending": "no", "why": "review submitted (CHANGES_REQUESTED)",
                              "state": "changes_requested", "pushed_since": "no", "author": "pat"});
        // Nothing declared: waiting on the author, grouped with blocked.
        apply(&s, &bundle(Value::Null, reviewed.clone()), Some("wk-1")).unwrap();
        let t = task(&s, "wk-1").unwrap();
        assert_eq!(
            t.review.unwrap().state.as_deref(),
            Some("CHANGES_REQUESTED")
        );
        let w = t.workflow.unwrap();
        assert_eq!((w.phase.as_str(), w.ball.as_str()), ("reviewed", "author"));
        assert_eq!(w.who, ["pat"]);
        // Declared blocked, with a session attached and waiting at its prompt.
        let blocked = json!({"state": "blocked", "on": "pat: the must-fix"});
        apply(&s, &bundle(blocked.clone(), reviewed.clone()), Some("wk-1")).unwrap();
        let w = task(&s, "wk-1").unwrap().workflow.unwrap();
        assert_eq!(w.ball, "external");
        assert_eq!(w.who, ["pat: the must-fix"]);
        assert!(w.flags.is_empty());
        // The author pushed: back to us, the declaration stale.
        let mut pushed = reviewed.clone();
        pushed["pending"] = json!("yes");
        pushed["pushed_since"] = json!("yes");
        apply(&s, &bundle(blocked, pushed), Some("wk-1")).unwrap();
        let w = task(&s, "wk-1").unwrap().workflow.unwrap();
        assert_eq!((w.phase.as_str(), w.ball.as_str()), ("reviewing", "me"));
        assert_eq!(w.flags, ["declared-stale"]);
        // A bad fact is reported and the part kept.
        let mut bad = reviewed;
        bad["pushed_since"] = json!("maybe");
        let out = apply(&s, &bundle(Value::Null, bad), Some("wk-1")).unwrap();
        assert_eq!(out["problems"][0]["part"], "review");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_review_verdict_is_written_whole_and_kept_when_absent() {
        let (s, dir) = store("review");
        let get =
            json!({"id": "wk-1", "title": "R", "status": "in_progress", "labels": ["pr-review"]});
        let with = |r: Value| json!({"tasks": [{"leaf": "wk-1", "get": get, "review": r}]});
        apply(
            &s,
            &with(json!({"pending": "yes", "why": "review requested"})),
            Some("wk-1"),
        )
        .unwrap();
        let r = task(&s, "wk-1").unwrap().review.unwrap();
        assert_eq!(
            (r.pending.as_str(), r.why.as_deref(), r.observed_at.as_str()),
            ("yes", Some("review requested"), T0)
        );
        // An absent or null verdict keeps the part.
        let none = json!({"tasks": [{"leaf": "wk-1", "get": get}]});
        apply(&s, &none, Some("wk-1")).unwrap();
        apply(&s, &with(Value::Null), Some("wk-1")).unwrap();
        assert_eq!(task(&s, "wk-1").unwrap().review.unwrap().pending, "yes");
        // A new verdict replaces the whole part, a missing why included.
        apply(&s, &with(json!({"pending": "no"})), Some("wk-1")).unwrap();
        let r = task(&s, "wk-1").unwrap().review.unwrap();
        assert_eq!((r.pending.as_str(), r.why), ("no", None));
        // Bad verdicts are reported and skipped: the part keeps what it had.
        for bad in [
            json!({"pending": "maybe"}),
            json!({"why": "x"}),
            json!({"pending": "yes", "why": 3}),
        ] {
            let out = apply(&s, &with(bad), Some("wk-1")).unwrap();
            assert_eq!(out["problems"][0]["part"], "review");
        }
        assert_eq!(task(&s, "wk-1").unwrap().review.unwrap().pending, "no");
        // A task that is not a review has no review key in its file.
        let other = json!({"tasks": [{"leaf": "wk-2", "get": {"id": "wk-2", "title": "O", "status": "in_progress"}}]});
        apply(&s, &other, Some("wk-2")).unwrap();
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(s.task_path("wk-2")).unwrap()).unwrap();
        assert!(raw.get("review").is_none_or(Value::is_null));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn one_task_and_bad_input() {
        let (s, dir) = store("one");
        let open = json!({"tasks": [{"leaf": "wk-4", "get": {"id": "wk-4", "title": "B", "status": "open"}}]});
        apply(&s, &open, Some("wk-4")).unwrap();
        assert!(task(&s, "wk-4").is_none(), "not active, no file: none made");
        let work = json!({"tasks": [{"leaf": "wk-4", "get": {"id": "wk-4", "title": "B", "status": "in_progress"}}]});
        let out = apply(&s, &work, Some("wk-4")).unwrap();
        assert_eq!(out["tasks"], 1);
        assert!(task(&s, "wk-4").is_some());
        assert!(
            !s.summary_path().exists(),
            "--task leaves context.json alone"
        );
        assert!(
            apply(&s, &work, Some("wk-5")).is_err(),
            "another task than --task"
        );
        assert!(
            apply(&s, &json!({"tasks": []}), None).is_err(),
            "full needs a list"
        );
        assert!(apply(&s, &json!({"list": {}}), None).is_err());
        let out = apply(&s, &json!({"list": [], "tasks": [{"get": {}}]}), None).unwrap();
        assert_eq!(out["problems"][0]["part"], "leaf");
        let out = apply(
            &s,
            &json!({"list": [], "tasks": [{"leaf": "x", "decisions": {}}]}),
            None,
        )
        .unwrap();
        assert_eq!(
            out["problems"][0],
            json!({"leaf": "x", "part": "decisions", "error": "decisions is a JSON array"})
        );
        // whoami asked and unanswered: user null, nothing hidden.
        apply(&s, &json!({"whoami": null, "list": list()}), None).unwrap();
        let sum: Summary = read::snapshot(&s.summary_path()).unwrap();
        assert!(sum.whoami.unwrap().user.is_none());
        assert_eq!(sum.tasks.unwrap().counts.hidden, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_branch_entry_with_no_repo_refreshes() {
        let (s, dir) = store("norepo");
        let bundle = json!({"list": list(), "tasks": [{"leaf": "wk-1", "get": list()[0],
            "branches": [
                {"repo": "widgets", "branch": "wk-1-x", "worktree": "/wt/wk-1", "status": "open"},
                {"branch": "wk-1-x", "status": "pr-open", "pr": "7"},
                {"branch": "wk-1-old", "status": "merged"}],
            "changes": [{"repo": "", "branch": "wk-1-x", "change":
                {"forge": "github", "repo": "acme/widgets", "number": 7, "url": "u",
                 "state": "open"}}]}]});
        let out = apply(&s, &bundle, None).unwrap();
        assert_eq!(out["problems"], json!([]));
        let items = task(&s, "wk-1").unwrap().branches.unwrap().items;
        assert_eq!(
            items.iter().map(|e| e.repo.as_deref()).collect::<Vec<_>>(),
            [Some("widgets"), Some("widgets"), None],
            "inherited from the same branch's entry; unknown when there is none"
        );
        assert_eq!(items[1].change.as_ref().unwrap().number, 7);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn one_bad_task_does_not_stop_the_others() {
        let (s, dir) = store("partial");
        let bundle = json!({"list": [list()[0], {"title": "no id"}, list()[2]], "tasks": [
            {"leaf": "wk-1", "get": list()[0], "branches": {"not": "an array"},
             "decisions": []},
            {"leaf": "wk-3", "get": list()[2], "branches": []}]});
        let out = apply(&s, &bundle, None).unwrap();
        assert_eq!(out["active"], json!(["wk-1", "wk-3"]));
        assert_eq!(out["tasks"], 2);
        let parts: Vec<_> = out["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["leaf"].as_str().unwrap(), p["part"].as_str().unwrap()))
            .collect();
        assert_eq!(parts, [("?", "list"), ("wk-1", "branches")]);
        let t1 = task(&s, "wk-1").unwrap();
        assert!(t1.branches.is_none(), "the bad part is skipped");
        assert!(
            t1.decisions.is_some() && t1.tracker.is_some(),
            "the rest is written"
        );
        assert!(task(&s, "wk-3").unwrap().branches.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
