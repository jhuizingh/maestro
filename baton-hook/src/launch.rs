//! `baton-hook launch --agent A --dir D (--pid P | --record-only)`: the provisional session record
//! (baton/references/state.md, "launches/"). The agent's session-start hook takes it over
//! (`event.rs`).
//!
//! Written twice per worker launch, in either order, into one record: by baton:start before its
//! launcher, `--record-only`, with no seat (`hooks/run launch --record-only`); and by the launch
//! step in the pane just before it execs the agent, with `--pid` and the pane. The pane is read
//! only with `--pid`: without one the caller is not the agent's pane. `--record-only` says so
//! explicitly, so a binary from before it refuses the call rather than recording the caller's pane.
//!
//! Run by `hooks/run launch`, which ignores what this prints and how it exits: the agent starts
//! either way. Prints one JSON object (`result`: `written`, `skipped` or `error`).

use crate::agent::Agent;
use crate::event::{Probe, RealProbe};
use crate::who::{self, Who};
use baton_state::{Launch, Store, Tmux, read};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: baton-hook [--baton-root DIR] launch --agent <claude-code|kiro> --dir DIR (--pid PID | --record-only)";

struct Opts {
    agent: Agent,
    dir: PathBuf,
    pid: Option<i64>,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let (mut agent, mut dir, mut pid, mut record_only) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--agent" => {
                let v = val()?;
                agent = Some(Agent::parse(&v).ok_or(format!("unknown agent '{v}'"))?);
            }
            "--dir" => dir = Some(PathBuf::from(val()?)),
            "--record-only" => record_only = true,
            "--pid" => {
                let v = val()?;
                pid = Some(
                    v.parse()
                        .map_err(|_| format!("--pid is a number, not '{v}'"))?,
                );
            }
            _ => return Err(format!("unexpected argument '{a}'")),
        }
    }
    if record_only == pid.is_some() {
        return Err("give exactly one of --pid and --record-only".into());
    }
    Ok(Opts {
        agent: agent.ok_or("--agent is required")?,
        dir: dir.ok_or("--dir is required")?,
        pid,
    })
}

/// Run it; `baton` is the plugin root. Returns the exit code.
pub fn main(args: &[String], baton: Option<PathBuf>) -> u8 {
    let out = match parse(args) {
        Err(e) => {
            eprintln!("baton-hook launch: {e}\n{USAGE}");
            json!({"result": "error", "error": e})
        }
        Ok(o) => run(&o, baton.as_deref()),
    };
    println!("{out}");
    u8::from(out["result"] == "error")
}

fn run(o: &Opts, baton: Option<&Path>) -> Value {
    let Some(baton) = baton.and_then(|b| std::fs::canonicalize(b).ok()) else {
        return json!({"result": "error", "error": "no baton root"});
    };
    let Some(who) = who::resolve_dir(&baton, &o.dir) else {
        return json!({"result": "skipped", "why": "not a baton session"});
    };
    if who.leaf.is_none() && o.pid.is_none() {
        // A home record is keyed by its seat, so one without a seat would never be taken over.
        return json!({"result": "skipped", "why": "a home launch is recorded from its pane only"});
    }
    let Some(root) = baton_state::paths::contexts_root() else {
        return json!({"result": "error", "error": "no state directory"});
    };
    let tmux = o.pid.and_then(|_| RealProbe.tmux());
    match record(&root, &who, o.agent, tmux, o.pid) {
        Ok((path, replaced)) => json!({"result": "written", "file": path, "replaced": replaced}),
        Err(e) => json!({"result": "error", "error": e.to_string()}),
    }
}

/// Write the record for `who`, after removing any other context's record in the same seat (a
/// pane holds one launch, whichever context it was for).
pub fn record(
    root: &Path,
    who: &Who,
    agent: Agent,
    tmux: Option<Tmux>,
    pid: Option<i64>,
) -> std::io::Result<(PathBuf, Vec<PathBuf>)> {
    let pane = tmux.as_ref().map(|t| t.pane_id.clone());
    let mut replaced = Vec::new();
    for name in read::contexts(root)
        .into_iter()
        .filter(|n| *n != who.context)
    {
        if let Ok(other) = Store::new(root, &name) {
            replaced.extend(other.take_launch(pane.as_deref(), pid, None, "")?);
        }
    }
    let store = Store::new(root, &who.context)?;
    let mut l = Launch::new(&who.context, &store.now());
    l.role = who.role.clone();
    l.leaf = who.leaf.clone();
    l.agent = agent.name().into();
    l.launch_dir = who.launch_dir.clone();
    l.tmux = tmux;
    l.pid = pid;
    let (path, gone) = store.write_launch(l)?;
    replaced.extend(gone);
    Ok((path, replaced))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn who(ctx: &str, leaf: Option<&str>) -> Who {
        Who {
            context: ctx.into(),
            role: if leaf.is_some() { "worker" } else { "home" }.into(),
            leaf: leaf.map(str::to_string),
            kind: "task".into(),
            branch: None,
            worktree: None,
            launch_dir: "/w/x".into(),
        }
    }

    fn pane(id: &str) -> Option<Tmux> {
        Some(Tmux {
            session: "s".into(),
            window: "1".into(),
            pane: "1".into(),
            pane_id: id.into(),
            extra: Default::default(),
        })
    }

    #[test]
    fn parses_and_refuses() {
        let o = parse(&a(&["--agent", "kiro", "--dir", "/w", "--pid", "12"])).unwrap();
        assert_eq!((o.agent, o.pid), (Agent::Kiro, Some(12)));
        assert!(parse(&a(&["--dir", "/w"])).is_err());
        assert!(parse(&a(&["--agent", "codex", "--dir", "/w"])).is_err());
        assert!(parse(&a(&["--agent", "kiro", "--dir", "/w", "--pid", "x"])).is_err());
        assert!(parse(&a(&["--agent", "kiro", "--dir"])).is_err());
        let o = parse(&a(&["--agent", "kiro", "--dir", "/w", "--record-only"])).unwrap();
        assert_eq!(o.pid, None);
        assert!(
            parse(&a(&["--agent", "kiro", "--dir", "/w"])).is_err(),
            "neither"
        );
        assert!(
            parse(&a(&[
                "--agent",
                "kiro",
                "--dir",
                "/w",
                "--pid",
                "1",
                "--record-only"
            ]))
            .is_err(),
            "both"
        );
    }

    #[test]
    fn writes_the_record_and_clears_the_seat_in_other_contexts() {
        let t = std::env::temp_dir().join(format!("baton-hook-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        record(
            &t,
            &who("home", None),
            Agent::ClaudeCode,
            pane("%3"),
            Some(7),
        )
        .unwrap();
        let (p, replaced) = record(
            &t,
            &who("work", Some("wk-1")),
            Agent::Kiro,
            pane("%3"),
            Some(8),
        )
        .unwrap();
        assert_eq!(replaced.len(), 1, "the other context's launch in pane %3");
        let l: Launch = read::snapshot(&p).unwrap();
        assert_eq!(l.leaf.as_deref(), Some("wk-1"));
        assert_eq!((l.agent.as_str(), l.role.as_str()), ("kiro", "worker"));
        assert_eq!((l.pid, l.pane_id()), (Some(8), Some("%3")));
        assert!(Store::new(&t, "home").unwrap().launches().is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_seatless_record_then_the_seated_one_is_one_record() {
        let t = std::env::temp_dir().join(format!("baton-hook-launch-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        record(
            &t,
            &who("home", None),
            Agent::ClaudeCode,
            pane("%3"),
            Some(7),
        )
        .unwrap();
        let w = who("work", Some("wk-1"));
        let (p, replaced) = record(&t, &w, Agent::Kiro, None, None).unwrap();
        assert!(replaced.is_empty(), "no seat: nothing else is cleared");
        assert_eq!(Store::new(&t, "home").unwrap().launches().len(), 1);
        let (p2, _) = record(&t, &w, Agent::Kiro, pane("%5"), Some(9)).unwrap();
        assert_eq!(p, p2);
        let s = Store::new(&t, "work").unwrap();
        assert_eq!(s.launches().len(), 1);
        let l: Launch = read::snapshot(&p).unwrap();
        assert_eq!((l.pid, l.pane_id()), (Some(9), Some("%5")));
        let _ = std::fs::remove_dir_all(&t);
    }
}
