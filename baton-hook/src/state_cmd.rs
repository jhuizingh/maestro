//! `baton-hook state …`: the lifecycle skills' writes to the state directory
//! (baton/references/state.md). The skills own the task file's descriptive fields; this is the
//! one way they write them, so the format stays in `baton-state`.
//!
//! ```text
//! baton-hook state write --context C --leaf L [--step S] [--detail D] [--title T] [--kind K]
//!     [--driver D] [--agent A] [--repo R] [--branch B] [--worktree W] [--change JSON]
//!     [--workflow JSON --cause C] [--no-create]
//! baton-hook state remove --context C --leaf L
//! baton-hook state prune --context C
//! ```
//!
//! Prints one JSON object (`result`, and what was written); exit 0 on success, 1 on a usage or
//! write error. Callers in skills treat a failure as non-fatal: the state is a view, not a record.

use baton_state::model::Body;
use baton_state::{Change, Event, Store, Workflow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

pub const USAGE: &str =
    "usage: baton-hook state write --context C --leaf L [--step S] [--detail D] [--title T]
           [--kind task|review] [--driver D] [--agent A] [--repo R] [--branch B] [--worktree W]
           [--change JSON] [--workflow JSON --cause C] [--no-create]
       baton-hook state remove --context C --leaf L
       baton-hook state prune --context C";

const VALUED: &[&str] = &[
    "context", "leaf", "step", "detail", "title", "kind", "driver", "agent", "repo", "branch",
    "worktree", "change", "workflow", "cause",
];

struct Opts {
    verb: String,
    v: HashMap<String, String>,
    no_create: bool,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut it = args.iter();
    let verb = it.next().ok_or("expected write, remove or prune")?.clone();
    if !matches!(verb.as_str(), "write" | "remove" | "prune") {
        return Err(format!("unknown state verb '{verb}'"));
    }
    let (mut v, mut no_create) = (HashMap::new(), false);
    while let Some(a) = it.next() {
        let Some(k) = a.strip_prefix("--") else {
            return Err(format!("unexpected argument '{a}'"));
        };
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
        _ => write(o, &store, leaf),
    }
}

fn write(o: &Opts, store: &Store, leaf: &str) -> Result<Value, String> {
    let get = |k: &str| o.v.get(k).filter(|s| !s.is_empty()).cloned();
    let change: Option<Option<Change>> = match o.v.get("change") {
        None => None,
        Some(s) if s.is_empty() || s == "null" => Some(None),
        Some(s) => Some(Some(
            serde_json::from_str(s).map_err(|e| format!("--change: {e}"))?,
        )),
    };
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
    let now = store.now();
    let written = store
        .update_task(leaf, !o.no_create, |t| {
            if let Some(v) = get("title") {
                t.title = v;
            }
            if let Some(v) = get("kind") {
                t.kind = v;
            }
            if let Some(v) = get("agent") {
                t.agent = v;
            }
            for (k, f) in [
                ("driver", &mut t.driver),
                ("repo", &mut t.repo),
                ("branch", &mut t.branch),
                ("worktree", &mut t.worktree),
            ] {
                if let Some(v) = get(k) {
                    *f = Some(v);
                }
            }
            if let Some(c) = change {
                t.change = c;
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

#[cfg(test)]
mod tests {
    use super::*;
    use baton_state::read;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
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
                "--title",
                "T"
            ]))
            .is_ok()
        );
        assert!(parse(&a(&["prune", "--context", "jbh"])).is_ok());
        for bad in [
            &["write", "--leaf", "l"][..],
            &["write", "--context", "jbh"],
            &["write", "--context", "jbh", "--leaf", ""],
            &["write", "--context", "jbh", "--leaf", "l", "--bogus", "x"],
            &["write", "--context", "jbh", "--leaf", "l", "--title"],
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
                "--title",
                "Do it",
                "--branch",
                "l-do-it",
                "--worktree",
                "/wt/l",
                "--agent",
                "claude-code",
                "--repo",
                "",
                "--driver",
                "Sam",
            ]),
            root.clone(),
        );
        assert_eq!(rc, 0);
        let change = r#"{"forge":"github","repo":"o/r","number":91,"url":"https://x/91","opened_at":"2026-12-03T20:15:00Z"}"#;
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
                    "--change",
                    change,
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
        assert_eq!(
            (
                t.title.as_str(),
                t.branch.as_deref(),
                t.repo.as_deref(),
                t.driver.as_deref()
            ),
            ("Do it", Some("l-do-it"), None, Some("Sam"))
        );
        assert_eq!(t.change.unwrap().number, 91);
        assert_eq!(t.workflow.unwrap().phase, "in-review");
        assert_eq!(
            (
                t.last_activity.what.as_str(),
                t.last_activity.source.as_str()
            ),
            ("pr", "skill:pr")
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
                    "--change",
                    "null"
                ]),
                root.clone()
            ),
            0
        );
        let t: baton_state::Task = read::snapshot(&store.task_path("l")).unwrap();
        assert!(t.change.is_none());
        assert_eq!(
            main(
                &a(&["write", "--context", "jbh", "--leaf", "l", "--change", "{"]),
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
}
