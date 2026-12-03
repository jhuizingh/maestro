//! One worktree, one writer (was hooks/guard-foreign-worktree.sh).
//!
//! Refuses git commands that write history when a session that belongs to one task runs them in
//! another task's worktree. The session's task is the identity carrier of the directory it was
//! launched in; a session launched where there is none (home) has no task and is never refused.
//! `BATON_FOREIGN_WORKTREE_OK=<the target's leaf>`, set in the command itself, allows it. What the
//! command parser can't see is listed in scripts/git-invocations.sh. Fails open.

use crate::proc::{git, run as run_prog, script};
use crate::{Hook, Outcome};
use std::path::Path;

const WRITES: [&str; 7] = [
    "commit",
    "push",
    "merge",
    "rebase",
    "revert",
    "cherry-pick",
    "am",
];

pub fn run(hook: &Hook) -> Outcome {
    let Some(call) = hook.agent.shell_call(&hook.payload) else {
        return Outcome::Allow;
    };
    // Every shell call pays for this check: no subprocess until the command could be a git write.
    let cmd = &call.command;
    if !cmd.contains("git")
        || ![
            "commit",
            "push",
            "merge",
            "rebase",
            "revert",
            "cherry-pick",
            " am",
        ]
        .iter()
        .any(|w| cmd.contains(w))
    {
        return Outcome::Allow;
    }
    check(hook, cmd, &call.cwd).unwrap_or(Outcome::Allow)
}

fn check(hook: &Hook, cmd: &str, cwd: &str) -> Option<Outcome> {
    let session = hook.agent.session_dir()?;
    // An inherited GIT_DIR would answer for every path asked about.
    // SAFETY: single-threaded; nothing else reads the environment concurrently.
    unsafe {
        for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"] {
            std::env::remove_var(k);
        }
    }
    let ident = script(&hook.baton, "task-identity.sh")?;
    let invocations = script(&hook.baton, "git-invocations.sh")?;
    let leaf_of = |dir: &str| {
        run_prog(&ident, &["--carrier-leaf", dir], None, None)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let own = leaf_of(session.to_str()?)?;
    let lines = run_prog(
        &invocations,
        &["--cwd", cwd, "--var", "BATON_FOREIGN_WORKTREE_OK"],
        None,
        Some(cmd),
    )?;

    let mut last: Option<(String, Option<String>)> = None;
    for line in lines.lines() {
        let (sub, rest) = line.split_once('\t').unwrap_or((line, line));
        let (target, ok) = rest.split_once('\t').unwrap_or((rest, rest));
        if !WRITES.contains(&sub) || target.is_empty() || !Path::new(target).is_dir() {
            continue;
        }
        let leaf = match &last {
            Some((t, l)) if t == target => l.clone(),
            _ => {
                let l = leaf_of(target);
                last = Some((target.to_string(), l.clone()));
                l
            }
        };
        let Some(leaf) = leaf else { continue };
        if leaf == own || ok == leaf {
            continue;
        }
        let top = git(Path::new(target), &["rev-parse", "--show-toplevel"])
            .unwrap_or_else(|| target.to_string());
        let session = session.display();
        return Some(Outcome::Block(format!(
            r#"baton: refusing 'git {sub}' — this session's task is {own}, but the worktree belongs to {leaf}.

  {top}

One worktree, one writer: this would land on {leaf}'s branch, and its PR. Nothing in this command
has run.

If the change is part of {own}, make it in this session's own worktree:

  {session}

If it is {leaf}'s work, hand it over: that task's session or the home session should make it. Only
if the user has told you to write to {leaf}'s worktree, say so in the command:

  BATON_FOREIGN_WORKTREE_OK={leaf} git {sub} …
"#
        )));
    }
    None
}
