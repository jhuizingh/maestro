//! Session start (was hooks/session-start-detect.sh): orient a session that opens in a baton
//! worktree or in a context's home. Silent everywhere else.
//!
//! kiro fires `SessionStart` only for a new session and `UserPromptSubmit` on every prompt (the
//! only thing a resume fires), so for kiro this runs once per session, on whichever comes first.
//! Claude Code fires `SessionStart` on resume and compaction too, and is answered every time.

use crate::agent::Agent;
use crate::proc::{expand_tilde, git, run as run_prog, script};
use crate::{Hook, Outcome, once};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn run(hook: &Hook) -> Outcome {
    if hook.agent == Agent::Kiro && !kiro_first(hook) {
        return Outcome::Allow;
    }
    match message(hook) {
        Some(m) => hook.agent.context(&m),
        None => Outcome::Allow,
    }
}

/// Whether this kiro hook call is the session's first. Without a usable marker, only a real
/// `SessionStart` speaks, so a prompt never repeats the note.
fn kiro_first(hook: &Hook) -> bool {
    let start = hook.agent.event(&hook.payload) != Some("UserPromptSubmit");
    match hook
        .agent
        .session_id(&hook.payload)
        .map(|s| once::first("started", &s))
    {
        Some(Ok(first)) => first,
        _ => start,
    }
}

/// The directory the session is in: the payload's `cwd`, else ours (the logical one, like `$PWD`).
fn session_cwd(payload: &Value) -> Option<PathBuf> {
    if let Some(c) = payload.get("cwd").and_then(Value::as_str)
        && Path::new(c).is_dir()
    {
        return Some(PathBuf::from(c));
    }
    let here = std::env::current_dir().ok()?;
    match std::env::var("PWD") {
        Ok(p) if std::fs::canonicalize(&p).ok() == std::fs::canonicalize(&here).ok() => {
            Some(p.into())
        }
        _ => Some(here),
    }
}

fn message(hook: &Hook) -> Option<String> {
    let cwd = session_cwd(&hook.payload)?;
    let gd = git(&cwd, &["rev-parse", "--git-dir"])?;
    let gd = cwd.join(gd);
    // A baton worktree is a linked worktree (its git dir has a `gitdir` file), or carries the
    // identity directly for the in-place work mode. No naming scheme is assumed.
    let worker = gd.join("gitdir").is_file() || gd.join("baton-identity").is_file();

    if !worker {
        let registry = std::env::var("BATON_REGISTRY").ok().unwrap_or_else(|| {
            format!(
                "{}/.config/baton/registry.yaml",
                std::env::var("HOME").unwrap_or_default()
            )
        });
        let has_ws = std::env::var("BATON_WORKSPACES").is_ok_and(|v| !v.is_empty());
        if !has_ws && !Path::new(&registry).is_file() {
            return None;
        }
    }

    let baton = &hook.baton;
    let resolver = script(baton, "resolve-context.sh")?;
    let ident = script(baton, "task-identity.sh")?;
    let tracker = script(baton, "tracker.sh")?;
    let ctx_raw = run_prog(&resolver, &[], Some(&cwd), None)?;
    let ctx: Value = serde_json::from_str(&ctx_raw).ok()?;
    let name = ctx.get("name").and_then(Value::as_str).unwrap_or("?");

    if !worker {
        return is_home(&cwd, &ctx).then(|| home_message(name, baton));
    }

    ctx.pointer("/task_tracking/dir")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())?;
    // The one identity seam: carrier, then directory name, then branch. A tracker-confirmed
    // fallback is backfilled, so the next read is authoritative.
    let cwd_s = cwd.to_str()?;
    let id = run_prog(
        &ident,
        &[
            "--worktree",
            cwd_s,
            "--context",
            "-",
            "--backfill",
            "--format",
            "json",
        ],
        Some(&cwd),
        Some(&ctx_raw),
    )?;
    let id: Value = serde_json::from_str(&id).ok()?;
    let leaf = id
        .get("leaf")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty())?;
    let br = id.get("branch").and_then(Value::as_str).unwrap_or("");
    // Say nothing unless the task exists, asked through the tracker seam (any backend).
    run_prog(
        &tracker,
        &["--context", "-", "get", leaf],
        Some(&cwd),
        Some(&ctx_raw),
    )?;
    Some(worker_message(hook.agent, name, leaf, br, baton))
}

/// The workspace or `home` itself; a member repo's clone, or another repository cloned inside
/// either, is not home.
pub(crate) fn is_home(cwd: &Path, ctx: &Value) -> bool {
    let Ok(here) = std::fs::canonicalize(cwd) else {
        return false;
    };
    let Some(top) = git(cwd, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    ["_workspace", "home"]
        .iter()
        .filter_map(|k| ctx.get(*k).and_then(Value::as_str))
        .filter(|d| !d.is_empty())
        .filter_map(|d| std::fs::canonicalize(expand_tilde(d)).ok())
        .filter(|d| git(d, &["rev-parse", "--show-toplevel"]).as_deref() == Some(top.as_str()))
        .any(|d| format!("{}/", here.display()).starts_with(&format!("{}/", d.display())))
}

fn home_message(name: &str, baton: &Path) -> String {
    let refs = baton.join("references/orchestrator-replies.md");
    let ask = baton.join("references/asking-questions.md");
    let decl = baton.join("references/declared-state.md");
    format!(
        "This is the home (orchestrator) session of baton context {name}. \
         Head each part of a reply that is about a task with a line `### <task-id>`, unless the turn \
         answers a single `[fermata <task-id>] …` message. \
         Ask the user in plain text, never a modal picker such as AskUserQuestion: run \
         `tracker.sh ask <task-id> --question … --option … --rec <n> --by orchestrator`, which \
         records the decision and `waiting-on-me` and prints the numbered question, then end that \
         task's section with the printed text, unchanged, down to its last line `Reply with a \
         number, or your own answer.` (one `ask` per question, never a free-text DECISION note; \
         format: {ask}), and `tracker.sh resolve` it once acted on; a question that replaces one \
         still open is asked with `--supersedes <old decision-id>`. \
         When you answer a `[fermata <task-id> <decision-id> question]` message, also record it with \
         `tracker.sh reply <task-id> <decision-id> --kind response`. \
         When you write to a task (note, state, decision, message to its worker), say so in its \
         section. Keep each task's declared state current as it moves (`tracker.sh state <task-id> \
         waiting-on-me|waiting-on-action --on \"<what the user must do>\"|working|…`; a merged PR \
         never leaves `waiting-on-review` behind; table: {decl}). Details: {refs}",
        ask = ask.display(),
        refs = refs.display(),
        decl = decl.display(),
    )
}

fn worker_message(agent: Agent, ctx: &str, leaf: &str, br: &str, baton: &Path) -> String {
    let ask = baton.join("references/asking-questions.md");
    let decl = baton.join("references/declared-state.md");
    format!(
        "This session is in a baton worktree (context: {ctx}) for bead {leaf} on branch {br}. \
         Run the {resume} skill to load the task and continue where it left off. \
         When you need the user to decide something, never open a modal picker such as \
         AskUserQuestion: run `tracker.sh ask {leaf} --question … --option … --rec <n> --by session`, \
         which records the decision and `waiting-on-me` and prints the numbered question, then end \
         your message with the printed text, unchanged, down to its last line `Reply with a number, \
         or your own answer.` \
         A message `[fermata <task-id> <decision-id> answer] …` is the user's answer to that decision \
         (fermata has already recorded it): act on it, then `tracker.sh resolve` it. \
         An answer typed in this pane is recorded by you: `tracker.sh reply <task-id> <decision-id> \
         --kind answer --by user --text …`, then resolve it once acted on. A question that replaces \
         one still open is asked with `--supersedes <old decision-id>`, which closes the old one. \
         One ending `question]` is a question about the decision: answer it, record your answer with \
         `tracker.sh reply <task-id> <decision-id> --kind response`, and leave the decision open. \
         Before ending a turn that waits on the user, declare it in that turn: \
         `ask` does it for a question, \
         `tracker.sh state {leaf} waiting-on-action --on \"<what the user must do>\"` when they have \
         to do something, `working` once you carry on; after a merge, never leave \
         `waiting-on-review` behind. The turn-end hook records whether you did ({decl}). \
         Details: {ask}",
        ask = ask.display(),
        decl = decl.display(),
        resume = agent.skill_ref("resume"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_note_names_the_resume_skill_as_each_agent_installs_it() {
        let b = Path::new("/b");
        let cc = worker_message(Agent::ClaudeCode, "c", "x-1", "br", b);
        let kiro = worker_message(Agent::Kiro, "c", "x-1", "br", b);
        assert!(cc.contains("Run the baton:resume skill"));
        assert!(kiro.contains("Run the baton-resume skill"));
        assert!(!kiro.contains("baton:resume"));
        assert!(cc.contains("tracker.sh state x-1 waiting-on-action --on"));
        for m in [&cc, &kiro] {
            assert!(m.contains("tracker.sh ask x-1 --question"));
            assert!(m.contains(crate::asks::FOOTER));
        }
        assert!(home_message("c", b).contains("tracker.sh ask <task-id> --question"));
        assert!(home_message("c", b).contains(crate::asks::FOOTER));
        assert!(cc.contains("/b/references/declared-state.md"));
        assert!(home_message("c", b).contains("waiting-on-action"));
    }
}
