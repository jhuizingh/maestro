//! Keep member repos' primary clones on their default branch (was hooks/guard-primary-clone.sh).
//!
//! Refuses branch-creating git commands (`checkout -b`, `switch -c`, `branch <name>`) in the
//! PRIMARY clone of a registered context's member repo. Allowed: anything in a linked worktree,
//! `git worktree add -b` anywhere, and repos no context manages. Fails open.

use crate::proc::{git, run as run_prog, script};
use crate::{Hook, Outcome, glob};
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;

// Matched a line at a time, as grep did: `[^|;&\n]` keeps a match inside one simple command.
static WORKTREE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bgit\b[^|;&\n]*\bworktree\b").unwrap());
static CREATES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bgit\b[^|;&\n]*(checkout[[:space:]]+(-b|-B)\b|switch[[:space:]]+(-c|-C|--create)\b|branch[[:space:]]+[^-[:space:]])",
    )
    .unwrap()
});
// The last `git -C <path>` on a line, as the greedy sed did.
static DASH_C: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^.*git[[:space:]]+-C[[:space:]]+"?([^"[:space:]]+)"?"#).unwrap()
});

/// A leading `~` becomes `$HOME`, as `${x/#\~/$HOME}` did.
fn tilde(p: &str) -> String {
    match p.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", std::env::var("HOME").unwrap_or_default()),
        None => p.to_string(),
    }
}

/// Whether `cmd` creates a branch outside `git worktree`.
pub fn creates_branch(cmd: &str) -> bool {
    if cmd.lines().any(|l| WORKTREE.is_match(l)) {
        return false;
    }
    cmd.lines().any(|l| CREATES.is_match(l))
}

/// The directory an explicit `git -C` names, if any.
pub fn dash_c_target(cmd: &str) -> Option<String> {
    cmd.lines()
        .find_map(|l| DASH_C.captures(l).map(|c| c[1].to_string()))
}

pub fn run(hook: &Hook) -> Outcome {
    let Some(call) = hook.agent.shell_call(&hook.payload) else {
        return Outcome::Allow;
    };
    // Every shell call pays for this check, so it is a substring test before any regex.
    let cmd = &call.command;
    if !(cmd.contains("checkout") || cmd.contains("switch") || cmd.contains("branch")) {
        return Outcome::Allow;
    }
    if !creates_branch(cmd) {
        return Outcome::Allow;
    }
    check(hook, &call.command, &call.cwd).unwrap_or(Outcome::Allow)
}

fn check(hook: &Hook, cmd: &str, cwd: &str) -> Option<Outcome> {
    let target = dash_c_target(cmd).unwrap_or_else(|| cwd.to_string());
    if target.is_empty() {
        return None;
    }
    let target = tilde(&target);
    let target = Path::new(&target);
    if !target.is_dir() {
        return None;
    }
    // The primary clone's git dir is its common dir; a linked worktree's is not.
    let git_dir = git(target, &["rev-parse", "--absolute-git-dir"])?;
    let common = git(
        target,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if git_dir != common {
        return None;
    }
    let top = git(target, &["rev-parse", "--show-toplevel"])?;

    let resolver = script(&hook.baton, "resolve-context.sh")?;
    let ctx: Value =
        serde_json::from_str(&run_prog(&resolver, &[], Some(Path::new(&top)), None)?).ok()?;
    let name = ctx
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())?;
    // The resolver falls back to the default context, so confirm this repo is really a member.
    let member = ctx
        .get("member_repos")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .filter(|p| !p.is_empty())
        .any(|p| glob::matches(&tilde(p), &top));
    if !member {
        return None;
    }

    let repo = Path::new(&top).file_name()?.to_string_lossy().into_owned();
    let field = |k: &str, d: &str| ctx.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
    let wt_base = field("worktree_base", "{code_root}/{repo}-worktrees")
        .replace("{code_root}", &field("code_root", "~/code"))
        .replace("{repo}", &repo);
    let start = hook.agent.skill_ref("start");
    Some(Outcome::Block(format!(
        r#"baton: refusing to create a branch in the primary clone of '{repo}' (context: {name}).

  {top}

The primary clone must stay on its default branch. git refuses to check out the same branch
in two worktrees at once, and that guard only works while the primary holds main — once the
primary wanders off, another worktree can silently land on main with no error.

Create a worktree instead:

  git -C "{top}" worktree add "{wt_base}/<branch>" -b <branch> origin/main

or run {start}, which does this for you and binds the worktree to a leaf bead.
"#
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_creating_forms() {
        for c in [
            "git checkout -b x",
            "git checkout -B x",
            "git switch -c x",
            "git switch --create x",
            "git -C /r branch feature",
            "cd /r && git checkout -b x",
        ] {
            assert!(creates_branch(c), "{c}");
        }
    }

    #[test]
    fn reading_deleting_and_worktrees_are_not() {
        for c in [
            "git checkout main",
            "git switch main",
            "git branch",
            "git branch -a",
            "git branch -d foo",
            "git branch --show-current",
            "git worktree add ../x -b x origin/main",
            "git status | grep branch x",
            "echo git; git branch\n-x",
        ] {
            assert!(!creates_branch(c), "{c}");
        }
    }

    #[test]
    fn finds_the_dash_c_target() {
        assert_eq!(
            dash_c_target("git -C /a checkout -b x").as_deref(),
            Some("/a")
        );
        assert_eq!(
            dash_c_target(r#"git -C "/a b" checkout -b x"#).as_deref(),
            Some("/a")
        );
        assert_eq!(
            dash_c_target("git -C /a log; git -C /b branch x").as_deref(),
            Some("/b")
        );
        assert_eq!(dash_c_target("git checkout -b x"), None);
    }
}
