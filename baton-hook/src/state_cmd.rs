//! `baton-hook state …`: the lifecycle skills' writes to the state directory
//! (baton/references/state.md). The skills own the task file's descriptive fields; this is the
//! one way they write them, so the format stays in `baton-state`.
//!
//! ```text
//! baton-hook state write --context C --leaf L [--step S] [--detail D] [--kind K]
//!     [--agent A] [--repo R] [--branch B] [--worktree W] [--tracker JSON]
//!     [--workflow JSON --cause C] [--no-create]
//! baton-hook state observe --context C --leaf L [--tracker JSON] [--decisions JSON]
//!     [--branches JSON] [--asked ID | --answered ID]
//! baton-hook state remove --context C --leaf L
//! baton-hook state prune --context C
//! baton-hook state derive [--now T] < inputs.json
//! baton-hook state sessions [--context C]
//! baton-hook state read [--context C]
//! baton-hook state refresh --context C [--plan | --task L] < JSON
//! ```
//!
//! `refresh` is the tracker owner's rebuild from what `scripts/state.sh refresh` read from the
//! tracker and the forge; its input and output are in `refresh.rs`.
//!
//! `derive` is the workflow state model's pure derivation (`baton_state::workflow`): the inputs
//! object on stdin, the derived phase, ball, flags and compatibility rendering on stdout. It
//! touches no state directory.
//!
//! `sessions` and `read` are the readers here, for baton's own scripts; neither writes anything.
//! `sessions` lists the live sessions on this machine (every context, or one), as the `{id, name,
//! cwd, status, waiting_for}` array `agent.sh sessions` promises (baton/references/sweep.md), plus
//! `leaf`, `context`, `agent` and `role`. `read` prints each context's `context.json` and task
//! files as they are: `[{context, summary, tasks, unreadable}]`, `summary` null when there is none
//! to read.
//!
//! `--tracker` takes the task object `tracker.sh get` printed, as it is, and writes the task
//! file's `tracker` part with `observed_at` now.
//!
//! `observe` is the tracker owner's write (state.md, "Who owns which fields"): `tracker.sh`
//! runs it after every write verb succeeds, with what the tracker shows now. `--tracker` is the
//! `get` object, `--decisions` the `decisions --all` array, `--branches` the `list-branches`
//! array; each given part is replaced whole, stamped `observed_at` now. It creates the task file
//! only for a task the tracker shows active (`TrackerTask::active`); any other task's file is
//! updated only if it already exists (it has local work here, or was active until this write).
//! Each branch keeps the forge's `change` it already had (matched by repo and branch): the forge
//! is read separately, and a tracker write says nothing about it. It does not touch
//! `last_activity`: a tracker write is not activity on this machine.
//!
//! `--asked` and `--answered` say which decision this write opened or answered, and log it as the
//! task's `question` or `answer` event (state.md, "events/"), from `--decisions`. One event per
//! question: none for a decision that mirrors a dialog, whose question the session hook logged.
//! Without them nothing is logged.
//!
//! Prints one JSON object (`result`, and what was written); exit 0 on success, 1 on a usage or
//! write error. Callers in skills treat a failure as non-fatal: the state is a view, not a record.

use baton_state::model::Body;
use baton_state::{BranchEntry, Decision, Event, Store, TrackerTask, Workflow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

pub const USAGE: &str = "usage: baton-hook state write --context C --leaf L [--step S] [--detail D]
           [--kind task|review] [--agent A] [--repo R] [--branch B] [--worktree W]
           [--tracker JSON] [--workflow JSON --cause C] [--no-create]
       baton-hook state observe --context C --leaf L [--tracker JSON] [--decisions JSON]
           [--branches JSON] [--asked ID | --answered ID]
       baton-hook state remove --context C --leaf L
       baton-hook state prune --context C
       baton-hook state derive [--now <RFC 3339>] < inputs.json
       baton-hook state sessions [--context C]
       baton-hook state read [--context C]
       baton-hook state refresh --context C [--plan | --task L] < JSON";

const VALUED: &[&str] = &[
    "context",
    "leaf",
    "step",
    "detail",
    "kind",
    "agent",
    "repo",
    "branch",
    "worktree",
    "tracker",
    "workflow",
    "cause",
    "decisions",
    "branches",
    "asked",
    "answered",
];

/// The options `observe` takes: only the tracker owner's parts.
const OBSERVE: &[&str] = &[
    "context",
    "leaf",
    "tracker",
    "decisions",
    "branches",
    "asked",
    "answered",
];

/// The `source` of the events a tracker write logs (state.md, "events/").
const SOURCE: &str = "tracker";

struct Opts {
    verb: String,
    v: HashMap<String, String>,
    no_create: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut it = args.iter();
    let verb = it
        .next()
        .ok_or("expected write, observe, remove or prune")?
        .clone();
    if !matches!(verb.as_str(), "write" | "observe" | "remove" | "prune") {
        return Err(format!("unknown state verb '{verb}'"));
    }
    let (mut v, mut no_create) = (HashMap::new(), false);
    while let Some(a) = it.next() {
        let Some(k) = a.strip_prefix("--") else {
            return Err(format!("unexpected argument '{a}'"));
        };
        if verb == "observe" && !OBSERVE.contains(&k) {
            return Err(format!("observe takes no '--{k}'"));
        }
        if k == "no-create" {
            no_create = true;
        } else if VALUED.contains(&k) {
            let val = it.next().ok_or_else(|| format!("--{k} needs a value"))?;
            v.insert(k.to_string(), val.clone());
        } else {
            return Err(format!("unknown option '--{k}'"));
        }
    }
    for k in ["context"]
        .into_iter()
        .chain((verb != "prune").then_some("leaf"))
    {
        if v.get(k).is_none_or(|s: &String| s.is_empty()) {
            return Err(format!("--{k} is required"));
        }
    }
    if verb == "write" {
        for k in ["decisions", "branches", "asked", "answered"] {
            if v.contains_key(k) {
                return Err(format!("--{k} is the tracker owner's: use observe"));
            }
        }
    }
    if v.contains_key("workflow") != v.contains_key("cause") {
        return Err("--workflow and --cause go together".into());
    }
    if let Some(k) = v.get("kind")
        && !matches!(k.as_str(), "task" | "review")
    {
        return Err(format!("--kind is task or review, not '{k}'"));
    }
    Ok(Opts { verb, v, no_create })
}

/// Run a `state` command; `root` overrides the contexts root (tests). Returns the exit code.
pub fn main(args: &[String], root: Option<PathBuf>) -> u8 {
    if args.first().map(String::as_str) == Some("derive") {
        let mut raw = String::new();
        if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw) {
            eprintln!("baton-hook state derive: stdin: {e}");
            return 1;
        }
        return match derive(&args[1..], &raw) {
            Ok(out) => {
                println!("{out}");
                0
            }
            Err(e) => {
                eprintln!("baton-hook state derive: {e}\n{USAGE}");
                1
            }
        };
    }
    if let Some(verb @ ("sessions" | "read")) = args.first().map(String::as_str) {
        let r = if verb == "sessions" {
            sessions(&args[1..], root)
        } else {
            read_state(&args[1..], root)
        };
        return match r {
            Ok(out) => {
                println!("{out}");
                0
            }
            Err(e) => {
                eprintln!("baton-hook state {verb}: {e}");
                1
            }
        };
    }
    if args.first().map(String::as_str) == Some("refresh") {
        let mut raw = String::new();
        if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw) {
            eprintln!("baton-hook state refresh: stdin: {e}");
            return 1;
        }
        return match refresh(&args[1..], &raw, root) {
            Ok(out) => {
                println!("{out}");
                0
            }
            Err(e) => {
                eprintln!("baton-hook state refresh: {e}");
                println!("{}", json!({"result": "error", "error": e}));
                1
            }
        };
    }
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("baton-hook state: {e}\n{USAGE}");
            return 1;
        }
    };
    match run(&o, root) {
        Ok(out) => {
            println!("{out}");
            0
        }
        Err(e) => {
            eprintln!("baton-hook state {}: {e}", o.verb);
            println!("{}", json!({"result": "error", "error": e}));
            1
        }
    }
}

fn run(o: &Opts, root: Option<PathBuf>) -> Result<Value, String> {
    let ctx = &o.v["context"];
    let store = match root {
        Some(r) => Store::new(&r, ctx),
        None => Store::open(ctx),
    }
    .map_err(|e| e.to_string())?;
    let leaf = o.v.get("leaf").map(String::as_str).unwrap_or("");
    match o.verb.as_str() {
        "remove" => {
            let gone = store.remove_task(leaf).map_err(|e| e.to_string())?;
            Ok(json!({"result": "removed", "files": gone}))
        }
        "prune" => {
            let gone = store
                .prune(baton_state::pid_alive)
                .map_err(|e| e.to_string())?;
            Ok(json!({"result": "pruned", "files": gone}))
        }
        "observe" => observe(o, &store, leaf),
        _ => write(o, &store, leaf),
    }
}

/// A `get` object as the `tracker` part; none for an absent or empty one (the tracker failed),
/// which leaves the part as it was.
fn tracker_part(o: &Opts, now: &str) -> Result<Option<TrackerTask>, String> {
    let Some(s) = o.v.get("tracker").filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let v: Value = serde_json::from_str(s).map_err(|e| format!("--tracker: {e}"))?;
    match &v {
        Value::Object(m) if m.is_empty() => Ok(None),
        _ => Ok(Some(
            TrackerTask::from_get(&v, now).map_err(|e| format!("--tracker: {e}"))?,
        )),
    }
}

/// `--decisions`/`--branches`: the seam's JSON array, parsed; none when absent or empty.
fn list_part(o: &Opts, k: &str) -> Result<Option<Value>, String> {
    match o.v.get(k).filter(|s| !s.trim().is_empty()) {
        None => Ok(None),
        Some(s) => serde_json::from_str(s)
            .map(Some)
            .map_err(|e| format!("--{k}: {e}")),
    }
}

fn observe(o: &Opts, store: &Store, leaf: &str) -> Result<Value, String> {
    let now = store.now();
    let tracker = tracker_part(o, &now)?;
    let decisions = match list_part(o, "decisions")? {
        None => None,
        Some(v) => Some(Decision::observe(&v, &now).map_err(|e| format!("--decisions: {e}"))?),
    };
    let branches = match list_part(o, "branches")? {
        None => None,
        Some(v) => Some(BranchEntry::observe(&v, &now).map_err(|e| format!("--branches: {e}"))?),
    };
    let create = tracker.as_ref().is_some_and(TrackerTask::active);
    // The log line first, as every writer does. A failed append must not cost the snapshot, so it
    // is reported after it.
    let mut logged = Ok(());
    if create || store.task_path(leaf).exists() {
        let find = |k: &str| {
            let id = o.v.get(k).filter(|s| !s.is_empty())?;
            decisions.as_ref()?.items.iter().find(|d| d.id == *id)
        };
        let body = match (find("asked"), find("answered")) {
            (Some(d), _) if !mirrors_dialog(store, leaf, d) => Some(Body::Question {
                text: d.question.clone(),
                options: d.options.clone(),
                decision: Some(d.id.clone()),
                tool: None,
            }),
            (None, Some(d)) => answer_of(d),
            _ => None,
        };
        if let Some(b) = body {
            logged = store.append(&Event::new(b, &now, SOURCE, None, Some(leaf)));
        }
    }
    let written = store
        .update_task(leaf, create, |t| {
            if let Some(tr) = tracker {
                t.tracker = Some(tr.keep_ancestry(t.tracker.as_ref()));
            }
            if let Some(d) = decisions {
                t.decisions = Some(d);
            }
            if let Some(mut b) = branches {
                let old = t.branches.as_ref().map(|o| &o.items[..]).unwrap_or(&[]);
                for e in &mut b.items {
                    e.change = old
                        .iter()
                        .find(|x| x.repo == e.repo && x.branch == e.branch)
                        .and_then(|x| x.change.clone());
                }
                t.branches = Some(b);
            }
        })
        .map_err(|e| e.to_string())?;
    logged.map_err(|e| format!("event log: {e}"))?;
    Ok(json!({"result": format!("{written:?}").to_lowercase(), "leaf": leaf}))
}

/// The decision's last answer, as an event. `reader` when it came through a channel (a frontend
/// passes `--via`), else the person answered in the session, which recorded it.
fn answer_of(d: &Decision) -> Option<Body> {
    let r = d.replies.iter().rev().find(|r| r.kind == "answer")?;
    let via = r.via.as_deref().is_some_and(|v| !v.is_empty());
    Some(Body::Answer {
        text: r.text.clone(),
        decision: Some(d.id.clone()),
        from: if via { "reader" } else { "person" }.into(),
    })
}

/// Whether `d` is a frontend's copy of a question in a dialog that is open in one of the task's
/// sessions (fermata poses those, so they can be answered there). The session hook logged that
/// question when the dialog opened, with its `tool`.
fn mirrors_dialog(store: &Store, leaf: &str, d: &Decision) -> bool {
    if d.asked_by.as_deref() != Some("session") {
        return false;
    }
    let open = store.sessions().into_iter().find_map(|(_, s)| {
        let s = s.ok()?;
        let w = s.waiting?;
        let ours = s.leaf.as_deref() == Some(leaf) && s.status != "ended";
        (ours && w.tool.is_some() && w.kind != "permission").then_some(w)
    });
    let Some(w) = open else { return false };
    let same = |text: &str| same_text(text, &d.question);
    same(&w.text)
        || baton_state::read::Cursor::new(store.log_path(Some(leaf)))
            .read_new()
            .into_iter()
            .flatten()
            .filter(|e| e.at >= w.since)
            .any(|e| matches!(e.body(), Some(Body::Question { text, tool: Some(_), .. }) if same(&text)))
}

/// Whether `copy` is `text`, trimmed, or the start of it cut with an ellipsis.
fn same_text(text: &str, copy: &str) -> bool {
    let (text, copy) = (text.trim(), copy.trim());
    text == copy
        || copy
            .strip_suffix('…')
            .is_some_and(|c| !c.is_empty() && text.starts_with(c))
}

fn write(o: &Opts, store: &Store, leaf: &str) -> Result<Value, String> {
    let get = |k: &str| o.v.get(k).filter(|s| !s.is_empty()).cloned();
    let now = store.now();
    let tracker = tracker_part(o, &now)?;
    let workflow: Option<Workflow> = match o.v.get("workflow") {
        None => None,
        Some(s) => Some(serde_json::from_str(s).map_err(|e| format!("--workflow: {e}"))?),
    };
    let step = get("step");
    let source = match &step {
        Some(s) => format!("skill:{s}"),
        None => "skill".into(),
    };
    let detail = get("detail").unwrap_or_default();
    let what = match (&step, detail.is_empty()) {
        (Some(s), true) => s.clone(),
        (Some(s), false) => format!("{s}: {detail}"),
        (None, _) => "update".into(),
    };
    let written = store
        .update_task(leaf, !o.no_create, |t| {
            if let Some(v) = get("kind") {
                t.kind = v;
            }
            for (k, f) in [
                ("agent", &mut t.agent),
                ("repo", &mut t.repo),
                ("branch", &mut t.branch),
                ("worktree", &mut t.worktree),
            ] {
                if let Some(v) = get(k) {
                    *f = Some(v);
                }
            }
            if let Some(tr) = tracker {
                t.tracker = Some(tr.keep_ancestry(t.tracker.as_ref()));
            }
            t.last_activity = baton_state::Activity {
                at: now.clone(),
                what,
                source: source.clone(),
                extra: Default::default(),
            };
        })
        .map_err(|e| e.to_string())?;
    let mut out = json!({"result": format!("{written:?}").to_lowercase(), "leaf": leaf});
    if !written.wrote() && written != baton_state::Written::Unchanged {
        return Ok(out);
    }
    if let Some(step) = &step {
        let ev = Event::new(
            Body::Lifecycle {
                step: step.clone(),
                detail,
            },
            &now,
            &source,
            None,
            Some(leaf),
        );
        store.append(&ev).map_err(|e| e.to_string())?;
    }
    if let Some(w) = workflow {
        let t = store
            .set_workflow(leaf, w, &o.v["cause"], &source, None)
            .map_err(|e| e.to_string())?;
        out["transition"] = Value::Bool(t.is_some());
    }
    Ok(out)
}

/// The readers' arguments: an optional `--context C`, and the contexts root.
fn reader_args(
    args: &[String],
    root: Option<PathBuf>,
) -> Result<(Option<String>, PathBuf), String> {
    let mut context = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--context" => {
                let v = it.next().ok_or("--context needs a value")?;
                if !baton_state::paths::valid_context(v) {
                    return Err(format!("--context: not a context name: '{v}'"));
                }
                context = Some(v.clone());
            }
            o => return Err(format!("unexpected argument '{o}'")),
        }
    }
    let root = root
        .or_else(baton_state::paths::contexts_root)
        .ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    Ok((context, root))
}

/// `state read`: each context's summary and task files, as written, for baton's scripts (the
/// sweep, `agent.sh sessions`). One entry per context with a directory, or exactly one for
/// `--context`. A missing `context.json` is `summary: null`. A file that can't be used is left
/// out and listed in `unreadable` (`{file, error}`), except an older schema's, which is history
/// (state.md, "Schema version").
fn read_state(args: &[String], root: Option<PathBuf>) -> Result<String, String> {
    use baton_state::read::{Context, ReadError};
    let (context, root) = reader_args(args, root)?;
    let names = match context {
        Some(c) => vec![c],
        None => baton_state::read::contexts(&root),
    };
    let mut out = Vec::new();
    for name in names {
        let c = Context::new(&root, &name);
        let mut unreadable = Vec::new();
        let mut skip = |p: &std::path::Path, e: ReadError| {
            unreadable.push(json!({"file": p.display().to_string(), "error": e.to_string()}));
        };
        let summary = match c.summary() {
            Ok(s) => Some(s),
            Err(ReadError::Missing | ReadError::OlderSchema(_)) => None,
            Err(e) => {
                skip(&c.dir.join(baton_state::paths::SUMMARY), e);
                None
            }
        };
        let mut tasks = Vec::new();
        for (p, r) in c.tasks() {
            match r {
                Ok(t) => tasks.push(t),
                Err(ReadError::OlderSchema(_)) => {}
                Err(e) => skip(&p, e),
            }
        }
        out.push(
            json!({"context": name, "summary": summary, "tasks": tasks, "unreadable": unreadable}),
        );
    }
    serde_json::to_string(&out).map_err(|e| e.to_string())
}

/// `state sessions`: the live sessions, normalised for `agent.sh sessions`. A file that can't be
/// read is skipped and named on stderr; the rest are still listed.
fn sessions(args: &[String], root: Option<PathBuf>) -> Result<String, String> {
    let (context, root) = reader_args(args, root)?;
    let (live, bad) =
        baton_state::read::live_sessions(&root, context.as_deref(), baton_state::pid_alive);
    for (p, e) in bad {
        eprintln!("baton-hook state sessions: skipped {}: {e}", p.display());
    }
    let out: Vec<Value> = live.iter().map(session_line).collect();
    serde_json::to_string(&out).map_err(|e| e.to_string())
}

/// One session as `agent.sh sessions` lists it. `needs_input` and `needs_permission` are both
/// `waiting`; `waiting_for` says which, with the start of what it asked.
fn session_line(s: &baton_state::Session) -> Value {
    let status = match s.status.as_str() {
        "working" => "working",
        "idle" => "idle",
        "needs_input" | "needs_permission" => "waiting",
        _ => "unknown",
    };
    let name = s
        .tmux
        .as_ref()
        .map(|t| t.session.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| s.leaf.clone());
    let waiting_for = s.waiting.as_ref().map(|w| {
        let first = w.text.lines().next().unwrap_or("").trim();
        let cut: String = first.chars().take(80).collect();
        match (cut.is_empty(), cut.len() < first.len()) {
            (true, _) => w.kind.clone(),
            (false, false) => format!("{}: {cut}", w.kind),
            (false, true) => format!("{}: {cut}…", w.kind),
        }
    });
    json!({
        "id": s.session_id, "name": name, "cwd": s.cwd, "status": status,
        "waiting_for": waiting_for, "leaf": s.leaf, "context": s.context,
        "agent": s.agent, "role": s.role,
    })
}

/// `state refresh`: the plan, or the bundle written (`refresh.rs`).
fn refresh(args: &[String], input: &str, root: Option<PathBuf>) -> Result<Value, String> {
    let (mut context, mut task, mut plan) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--context" => context = Some(it.next().ok_or("--context needs a value")?.clone()),
            "--task" => {
                let v = it.next().ok_or("--task needs a value")?;
                if v.is_empty() {
                    return Err("--task needs a value".into());
                }
                task = Some(v.clone());
            }
            "--plan" => plan = true,
            o => return Err(format!("unexpected argument '{o}'")),
        }
    }
    let context = context
        .filter(|c| !c.is_empty())
        .ok_or("--context is required")?;
    if plan && task.is_some() {
        return Err("--plan and --task do not go together".into());
    }
    let input: Value = serde_json::from_str(input).map_err(|e| format!("stdin: {e}"))?;
    if !input.is_object() {
        return Err("stdin: expected a JSON object".into());
    }
    let store = match root {
        Some(r) => Store::new(&r, &context),
        None => Store::open(&context),
    }
    .map_err(|e| e.to_string())?;
    if plan {
        crate::refresh::plan(&store, &input)
    } else {
        crate::refresh::apply(&store, &input, task.as_deref())
    }
}

/// `state derive`: the inputs JSON in, the derived workflow state out.
fn derive(args: &[String], input: &str) -> Result<String, String> {
    let mut now = chrono::Utc::now();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--now" => {
                let v = it.next().ok_or("--now needs a value")?;
                now = baton_state::parse_time(v)
                    .ok_or_else(|| format!("--now: not a time: '{v}'"))?;
            }
            o => return Err(format!("unexpected argument '{o}'")),
        }
    }
    let input = if input.trim().is_empty() { "{}" } else { input };
    let inputs: baton_state::workflow::Inputs =
        serde_json::from_str(input).map_err(|e| format!("inputs: {e}"))?;
    let d = baton_state::workflow::derive(&inputs, now);
    serde_json::to_string(&d).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use baton_state::read;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn refresh_arguments() {
        let dir = std::env::temp_dir().join(format!("baton-hook-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = Some(dir.clone());
        let plan = refresh(
            &a(&["--context", "jbh", "--plan"]),
            r#"{"list":[]}"#,
            r.clone(),
        );
        assert_eq!(plan.unwrap(), json!({"fetch": []}));
        assert!(refresh(&a(&["--context", "jbh"]), r#"{"list":[]}"#, r.clone()).is_ok());
        for (args, input) in [
            (&["--plan"][..], "{}"),
            (&["--context", "jbh", "--plan", "--task", "l"], "{}"),
            (&["--context", "jbh", "--task", ""], "{}"),
            (&["--context", "jbh", "--bogus"], "{}"),
            (&["--context", "jbh"], "["),
            (&["--context", "jbh"], "[]"),
            (&["--context", "Bad"], r#"{"list":[]}"#),
        ] {
            assert!(
                refresh(&a(args), input, r.clone()).is_err(),
                "{args:?} {input}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn derives() {
        let out = derive(
            &a(&["--now", "2026-12-04T12:00:00Z"]),
            r#"{"tracker":{"status":"open"},"git":{"branch":"yes","merged":"no","has_work":"yes","dirty":"no"}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["phase"], "active");
        assert_eq!(v["compat"]["state"], "in-progress");
        assert_eq!(
            serde_json::from_str::<Value>(&derive(&[], "").unwrap()).unwrap()["ball"],
            "unknown"
        );
        assert!(derive(&[], r#"{"git":{"merged":"maybe"}}"#).is_err());
        assert!(derive(&a(&["--now", "soon"]), "{}").is_err());
        assert!(derive(&a(&["--bogus"]), "{}").is_err());
    }

    #[test]
    fn lists_live_sessions() {
        let dir = std::env::temp_dir().join(format!("baton-hook-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir, "jbh").unwrap();
        store
            .update_session("w1", true, |s| {
                s.status = "needs_permission".into();
                s.role = "worker".into();
                s.agent = "claude-code".into();
                s.leaf = Some("jbh-1".into());
                s.cwd = "/wt/jbh-1".into();
                s.waiting = Some(baton_state::Waiting::new(
                    "permission",
                    "Bash: rm -rf build\nand more",
                    "t",
                ));
            })
            .unwrap();
        store
            .update_session("h1", true, |s| {
                s.status = "idle".into();
                s.tmux = Some(baton_state::Tmux {
                    session: "jbh".into(),
                    ..Default::default()
                });
            })
            .unwrap();
        store
            .update_session("x", true, |s| s.status = "ended".into())
            .unwrap();
        let out: Value = serde_json::from_str(&sessions(&[], Some(dir.clone())).unwrap()).unwrap();
        assert_eq!(
            out,
            json!([
                {"id": "h1", "name": "jbh", "cwd": "", "status": "idle", "waiting_for": null,
                 "leaf": null, "context": "jbh", "agent": "", "role": "home"},
                {"id": "w1", "name": "jbh-1", "cwd": "/wt/jbh-1", "status": "waiting",
                 "waiting_for": "permission: Bash: rm -rf build", "leaf": "jbh-1",
                 "context": "jbh", "agent": "claude-code", "role": "worker"},
            ])
        );
        assert_eq!(
            sessions(&a(&["--context", "other"]), Some(dir.clone())).unwrap(),
            "[]"
        );
        assert!(sessions(&a(&["--context", "Bad"]), Some(dir.clone())).is_err());
        assert!(sessions(&a(&["--context"]), Some(dir.clone())).is_err());
        assert!(sessions(&a(&["extra"]), Some(dir.clone())).is_err());
        let long = "q".repeat(100);
        assert_eq!(
            session_line(&{
                let mut s = baton_state::Session::new("s", "jbh", "t");
                s.status = "mystery".into();
                s.waiting = Some(baton_state::Waiting::new("question", &long, "t"));
                s
            })["waiting_for"],
            format!("question: {}…", "q".repeat(80))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_summary_and_tasks() {
        let dir = std::env::temp_dir().join(format!("baton-hook-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir, "jbh").unwrap();
        store
            .update_task("jbh-1", true, |t| t.worktree = Some("/wt/jbh-1".into()))
            .unwrap();
        store
            .update_task("jbh-2", true, |t| t.kind = "review".into())
            .unwrap();
        std::fs::write(store.task_path("bad"), "{").unwrap();
        std::fs::write(
            store.task_path("old"),
            r#"{"schema":1,"leaf":"old","context":"jbh"}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(
            &read_state(&a(&["--context", "jbh"]), Some(dir.clone())).unwrap(),
        )
        .unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["context"], "jbh");
        assert_eq!(v[0]["summary"], Value::Null);
        let leaves: Vec<_> = v[0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["leaf"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(leaves, ["jbh-1", "jbh-2"]);
        assert_eq!(v[0]["tasks"][0]["worktree"], "/wt/jbh-1");
        assert_eq!(v[0]["tasks"][0]["schema"], 2);
        let bad = &v[0]["unreadable"];
        assert_eq!(
            bad.as_array().unwrap().len(),
            1,
            "the old schema is not listed"
        );
        assert!(bad[0]["file"].as_str().unwrap().ends_with("tasks/bad.json"));
        assert!(
            bad[0]["error"]
                .as_str()
                .unwrap()
                .starts_with("does not parse")
        );
        store
            .update_summary(|s| {
                s.whoami = None;
            })
            .unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let v: Value = serde_json::from_str(&read_state(&[], Some(dir.clone())).unwrap()).unwrap();
        assert_eq!(v[0]["context"], "jbh");
        assert_eq!(v[0]["summary"]["context"], "jbh");
        assert_eq!(
            v[1],
            json!({"context": "other", "summary": null, "tasks": [], "unreadable": []})
        );
        assert_eq!(
            read_state(&a(&["--context", "none"]), Some(dir.clone())).unwrap(),
            r#"[{"context":"none","summary":null,"tasks":[],"unreadable":[]}]"#
        );
        assert!(read_state(&a(&["--context", "Bad"]), Some(dir.clone())).is_err());
        assert!(read_state(&a(&["extra"]), Some(dir.clone())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_and_refuses() {
        assert!(
            parse(&a(&[
                "write",
                "--context",
                "jbh",
                "--leaf",
                "l",
                "--tracker",
                "{}"
            ]))
            .is_ok()
        );
        assert!(parse(&a(&["prune", "--context", "jbh"])).is_ok());
        for bad in [
            &["write", "--leaf", "l"][..],
            &["write", "--context", "jbh"],
            &["write", "--context", "jbh", "--leaf", ""],
            &["write", "--context", "jbh", "--leaf", "l", "--bogus", "x"],
            &["write", "--context", "jbh", "--leaf", "l", "--tracker"],
            &["write", "--context", "jbh", "--leaf", "l", "--title", "T"],
            &[
                "write",
                "--context",
                "jbh",
                "--leaf",
                "l",
                "--workflow",
                "{}",
            ],
            &["write", "--context", "jbh", "--leaf", "l", "--kind", "epic"],
            &["delete", "--context", "jbh"],
            &[],
        ] {
            assert!(parse(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn writes_lifecycle_facts_and_removes() {
        let dir = std::env::temp_dir().join(format!("baton-hook-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = Some(dir.clone());
        assert_eq!(
            main(
                &a(&[
                    "write",
                    "--context",
                    "jbh",
                    "--leaf",
                    "l",
                    "--no-create",
                    "--step",
                    "pr"
                ]),
                root.clone()
            ),
            0
        );
        let store = Store::new(&dir, "jbh").unwrap();
        assert!(!store.task_path("l").exists(), "--no-create");
        let rc = main(
            &a(&[
                "write",
                "--context",
                "jbh",
                "--leaf",
                "l",
                "--step",
                "start",
                "--detail",
                "worktree created",
                "--tracker",
                r#"{"id":"l","title":"Do it","status":"in_progress","assignee":"Sam"}"#,
                "--branch",
                "l-do-it",
                "--worktree",
                "/wt/l",
                "--agent",
                "claude-code",
                "--repo",
                "",
            ]),
            root.clone(),
        );
        assert_eq!(rc, 0);
        let wf = r#"{"phase":"in-review","ball":"reviewer","who":[],"flags":[],"inputs":{},"observed_at":{},"derived_at":"2026-12-03T20:16:02Z"}"#;
        assert_eq!(
            main(
                &a(&[
                    "write",
                    "--context",
                    "jbh",
                    "--leaf",
                    "l",
                    "--step",
                    "pr",
                    "--workflow",
                    wf,
                    "--cause",
                    "pr opened"
                ]),
                root.clone()
            ),
            0
        );
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        let tr = t.tracker.as_ref().unwrap();
        assert_eq!(
            (
                tr.title.as_str(),
                tr.assignee.as_deref(),
                t.branch.as_deref(),
                t.repo.as_deref(),
                t.agent.as_deref()
            ),
            (
                "Do it",
                Some("Sam"),
                Some("l-do-it"),
                None,
                Some("claude-code")
            )
        );
        assert!(!tr.observed_at.is_empty());
        assert_eq!(t.workflow.unwrap().phase, "in-review");
        // The pr write changed only the activity stamp, within the minute: coalesced.
        assert_eq!(
            (
                t.last_activity.what.as_str(),
                t.last_activity.source.as_str()
            ),
            ("start: worktree created", "skill:start")
        );
        let evs: Vec<_> = read::Cursor::new(store.log_path(Some("l")))
            .read_new()
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let kinds: Vec<_> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["lifecycle", "lifecycle", "transition"]);
        assert_eq!(evs[0].fields["detail"], "worktree created");
        assert_eq!(
            main(
                &a(&[
                    "write",
                    "--context",
                    "jbh",
                    "--leaf",
                    "l",
                    "--tracker",
                    "{}"
                ]),
                root.clone()
            ),
            0
        );
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        assert_eq!(
            t.tracker.unwrap().title,
            "Do it",
            "an empty get leaves the part as it was"
        );
        assert_eq!(
            main(
                &a(&["write", "--context", "jbh", "--leaf", "l", "--tracker", "{"]),
                root.clone()
            ),
            1
        );
        assert_eq!(
            main(
                &a(&["remove", "--context", "jbh", "--leaf", "l"]),
                root.clone()
            ),
            0
        );
        assert!(!store.task_path("l").exists() && !store.log_path(Some("l")).exists());
        assert_eq!(
            main(&a(&["write", "--context", "Bad", "--leaf", "l"]), root),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_decision_write_logs_its_question_and_answer() {
        let dir = std::env::temp_dir().join(format!("baton-hook-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir, "jbh").unwrap();
        let obs = |leaf: &str, status: &str, decisions: &str, extra: &[&str]| {
            let tracker = json!({"id": leaf, "title": "T", "status": status}).to_string();
            let mut v = a(&["observe", "--context", "jbh", "--leaf", leaf]);
            v.extend(a(&["--tracker", &tracker, "--decisions", decisions]));
            v.extend(a(extra));
            main(&v, Some(dir.clone()))
        };
        let events = |leaf: &str| -> Vec<Event> {
            read::Cursor::new(store.log_path(Some(leaf)))
                .read_new()
                .into_iter()
                .map(Result::unwrap)
                .collect()
        };
        let open = r#"[{"id":"d0","question":"Old?","options":[],"status":"open"},
            {"id":"d1","question":"Q?","options":["a","b"],"asked_by":"session","status":"open"}]"#;
        assert_eq!(obs("l", "in_progress", open, &["--asked", "d1"]), 0);
        let ev = events("l");
        assert_eq!(ev.len(), 1);
        assert_eq!(
            (
                ev[0].source.as_str(),
                ev[0].session_id.as_deref(),
                ev[0].leaf.as_deref()
            ),
            ("tracker", None, Some("l"))
        );
        assert_eq!(
            ev[0].body().unwrap(),
            Body::Question {
                text: "Q?".into(),
                options: vec!["a".into(), "b".into()],
                decision: Some("d1".into()),
                tool: None
            }
        );
        // The answer: the last one given, and who typed it.
        let answered = |via: &str| {
            format!(
                r#"[{{"id":"d1","question":"Q?","options":["a","b"],"status":"answered","replies":[
                  {{"kind":"answer","text":"1","at":"2026-12-01T00:00:00Z","by":"user","via":null}},
                  {{"kind":"answer","text":"Option 2: b","at":"2026-12-01T00:01:00Z","by":"user","via":{via}}}]}}]"#
            )
        };
        for (via, from) in [("null", "person"), (r#""fermata""#, "reader")] {
            assert_eq!(
                obs("l", "in_progress", &answered(via), &["--answered", "d1"]),
                0
            );
            assert_eq!(
                events("l").last().unwrap().body().unwrap(),
                Body::Answer {
                    text: "Option 2: b".into(),
                    decision: Some("d1".into()),
                    from: from.into()
                }
            );
        }
        // An id the list lacks logs nothing; neither does a task with no file that isn't active.
        assert_eq!(obs("l", "in_progress", open, &["--asked", "d9"]), 0);
        assert_eq!(events("l").len(), 3);
        assert_eq!(obs("other", "closed", open, &["--asked", "d1"]), 0);
        assert!(!store.log_path(Some("other")).exists());

        // A frontend's copy of an open dialog: the hook already logged each of its questions.
        let long = "x".repeat(2100);
        let at = store.now();
        for text in ["First?", &long] {
            let q = Body::Question {
                text: text.into(),
                options: vec![],
                decision: None,
                tool: Some("AskUserQuestion".into()),
            };
            store
                .append(&Event::new(
                    q,
                    &at,
                    "hook:claude-code",
                    Some("s"),
                    Some("l"),
                ))
                .unwrap();
        }
        store
            .update_session("s", true, |s| {
                s.leaf = Some("l".into());
                s.status = "needs_input".into();
                let mut w = baton_state::Waiting::new("question", "First?", &at);
                w.tool = Some("AskUserQuestion".into());
                s.waiting = Some(w);
            })
            .unwrap();
        let n = events("l").len();
        let posed = |q: &str, by: &str| {
            json!([{"id":"d2","question":q,"options":[],"asked_by":by,"status":"open"}]).to_string()
        };
        let cut = format!("{}…", "x".repeat(2000));
        for q in ["First?", cut.as_str()] {
            assert_eq!(
                obs("l", "in_progress", &posed(q, "session"), &["--asked", "d2"]),
                0
            );
        }
        assert_eq!(
            events("l").len(),
            n,
            "no second event for a mirrored dialog"
        );
        // Another question while the dialog is open is its own.
        assert_eq!(
            obs(
                "l",
                "in_progress",
                &posed("Else?", "session"),
                &["--asked", "d2"]
            ),
            0
        );
        assert_eq!(
            obs(
                "l",
                "in_progress",
                &posed("First?", "orchestrator"),
                &["--asked", "d2"]
            ),
            0
        );
        assert_eq!(events("l").len(), n + 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn observes_the_tracker_parts() {
        let dir = std::env::temp_dir().join(format!("baton-hook-obs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = Some(dir.clone());
        let store = Store::new(&dir, "jbh").unwrap();
        let obs = |extra: &[&str]| {
            let mut v = a(&["observe", "--context", "jbh", "--leaf", "l"]);
            v.extend(a(extra));
            main(&v, root.clone())
        };
        // Not active, no file: nothing is created.
        assert_eq!(
            obs(&["--tracker", r#"{"id":"l","title":"T","status":"open"}"#]),
            0
        );
        assert!(!store.task_path("l").exists());
        // Active: created, with each part given.
        let br = r#"[{"repo":"w","branch":"l-x","worktree":"/wt","status":"open"}]"#;
        assert_eq!(
            obs(&[
                "--tracker",
                r#"{"id":"l","title":"T","status":"in_progress"}"#,
                "--decisions",
                r#"[{"id":"d1","question":"Q?","options":["a"],"status":"open"}]"#,
                "--branches",
                br,
            ]),
            0
        );
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        assert_eq!(t.tracker.as_ref().unwrap().status, "in_progress");
        assert_eq!(t.decisions.as_ref().unwrap().items[0].id, "d1");
        assert_eq!(t.last_activity.what, "created", "observe is not activity");
        assert!(!store.log_path(Some("l")).exists(), "and logs no event");
        assert_eq!(t.decisions.as_ref().unwrap().items[0].status, "open");
        // A branch keeps the change the forge last showed on it.
        store
            .update_task("l", false, |t| {
                let b = &mut t.branches.as_mut().unwrap().items[0];
                b.change = Some(
                    baton_state::ObservedChange::from_change(
                        &json!({"forge":"github","repo":"o/w","number":7,"url":"u",
                                "state":"open","draft":false,"merged_at":null,"mergeable":"yes"}),
                        "2026-12-01T00:00:00Z",
                    )
                    .unwrap(),
                );
            })
            .unwrap();
        let br2 = r#"[{"repo":"w","branch":"l-x","worktree":"/wt","status":"pr-open","pr":"7"},
                      {"repo":"w","branch":"l-y","worktree":"/wt2","status":"open"}]"#;
        assert_eq!(obs(&["--branches", br2]), 0);
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        let items = &t.branches.as_ref().unwrap().items;
        assert_eq!(items[0].status, "pr-open");
        assert_eq!(items[0].change.as_ref().unwrap().number, 7);
        assert!(items[1].change.is_none());
        assert_eq!(
            t.decisions.as_ref().unwrap().items.len(),
            1,
            "a part not given is kept"
        );
        // Closed: an existing file is still updated (removal is the refresh's job).
        assert_eq!(
            obs(&["--tracker", r#"{"id":"l","title":"T","status":"closed"}"#]),
            0
        );
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        assert_eq!(t.tracker.unwrap().status, "closed");
        // Bad input is an error; skill-only options are refused.
        assert_eq!(obs(&["--decisions", "{"]), 1);
        assert_eq!(obs(&["--branches", "{}"]), 1);
        assert!(
            parse(&a(&[
                "observe",
                "--context",
                "c",
                "--leaf",
                "l",
                "--step",
                "pr"
            ]))
            .is_err()
        );
        assert!(
            parse(&a(&[
                "write",
                "--context",
                "c",
                "--leaf",
                "l",
                "--decisions",
                "[]"
            ]))
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
