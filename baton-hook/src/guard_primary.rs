//! Keep member repos' primary clones on their default branch (was hooks/guard-primary-clone.sh).
//!
//! Refuses branch-creating git commands (`checkout -b`, `switch -c`, `--track`, `branch <name>`) in the
//! PRIMARY clone of a registered context's member repo. Allowed: anything in a linked worktree,
//! `git worktree add -b` anywhere, and repos no context manages.
//!
//! What counts is what the command would run, read by scripts/git-invocations.sh: text inside
//! quotes, heredoc bodies and comments is not a command, so prose that quotes `git checkout -b` is
//! never refused. Where the parser can't see what runs, the guard falls back to matching the raw
//! text, as it always did: when the parser itself is missing or fails, and for an `eval`, `sh -c`,
//! `xargs` or the like (`--opaque`). A branch-creating invocation in a directory the parser can't
//! resolve is checked against `git -C`'s target or the call's cwd. Beyond that it fails open: a
//! target that is not a member's primary clone, or a question git can't answer, allows the call.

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

/// Whether the raw text of `cmd` looks like it creates a branch outside `git worktree`. The
/// fallback for commands the parser can't read.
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

/// Whether `git <sub> <args>` creates a branch. An empty argument is one the parser couldn't
/// resolve.
pub fn creates(sub: &str, args: &[&str]) -> bool {
    let opts = || args.iter().take_while(|a| **a != "--");
    let short = |a: &str, set: &[char]| {
        a.strip_prefix('-')
            .filter(|o| !o.starts_with('-'))
            .is_some_and(|o| o.chars().any(|c| set.contains(&c)))
    };
    let long = |a: &str, names: &[&str]| {
        a.strip_prefix("--")
            .is_some_and(|o| names.contains(&o.split('=').next().unwrap_or(o)))
    };
    match sub {
        // `--track <remote>/<name>` makes a local <name>, as `-b` does.
        "checkout" => opts().any(|a| short(a, &['b', 'B', 't']) || long(a, &["orphan", "track"])),
        "switch" => opts().any(|a| {
            short(a, &['c', 'C', 't']) || long(a, &["create", "force-create", "orphan", "track"])
        }),
        "branch" => {
            // Any mode flag makes it something other than creation; otherwise a name creates one.
            // An unresolved argument counts as a name.
            let mode = opts().any(|a| {
                short(a, &['d', 'D', 'm', 'M', 'c', 'C', 'l', 'a', 'r', 'u'])
                    || long(
                        a,
                        &[
                            "delete",
                            "move",
                            "copy",
                            "list",
                            "all",
                            "remotes",
                            "show-current",
                            "set-upstream-to",
                            "set-upstream",
                            "unset-upstream",
                            "edit-description",
                            "contains",
                            "no-contains",
                            "merged",
                            "no-merged",
                            "points-at",
                            "sort",
                            "format",
                        ],
                    )
            });
            !mode && args.iter().any(|a| a.is_empty() || !a.starts_with('-'))
        }
        _ => false,
    }
}

/// The directories `cmd` would create a branch in. `invocations` is git-invocations.sh's output
/// (`--args --opaque`), `None` when it couldn't be had. A directory the parser couldn't resolve
/// is `git -C`'s target or `cwd`, as the raw-text match always took it.
pub fn targets(cmd: &str, cwd: &str, invocations: Option<&str>) -> Vec<String> {
    let fallback = || dash_c_target(cmd).unwrap_or_else(|| cwd.to_string());
    let Some(lines) = invocations else {
        return if creates_branch(cmd) {
            vec![fallback()]
        } else {
            vec![]
        };
    };
    let mut out: Vec<String> = Vec::new();
    for line in lines.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let (sub, dir) = (f[0], f.get(1).copied().unwrap_or(""));
        let hit = if sub == "!" {
            creates_branch(cmd)
        } else {
            creates(sub, f.get(3..).unwrap_or(&[]))
        };
        if !hit {
            continue;
        }
        let t = if dir.is_empty() {
            fallback()
        } else {
            dir.to_string()
        };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

pub fn run(hook: &Hook) -> Outcome {
    let Some(call) = hook.agent.shell_call(&hook.payload) else {
        return Outcome::Allow;
    };
    // Every shell call pays for this check, so it is a substring test before any subprocess.
    let cmd = &call.command;
    if !(cmd.contains("checkout") || cmd.contains("switch") || cmd.contains("branch")) {
        return Outcome::Allow;
    }
    let lines = script(&hook.baton, "git-invocations.sh").and_then(|p| {
        run_prog(
            &p,
            &["--cwd", &call.cwd, "--args", "--opaque"],
            None,
            Some(cmd),
        )
    });
    targets(cmd, &call.cwd, lines.as_deref())
        .iter()
        .find_map(|t| check(hook, t))
        .unwrap_or(Outcome::Allow)
}

fn check(hook: &Hook, target: &str) -> Option<Outcome> {
    if target.is_empty() {
        return None;
    }
    let target = tilde(target);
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
    fn creating_invocations() {
        let yes: [(&str, &[&str]); 13] = [
            ("checkout", &["--track", "origin/x"]),
            ("checkout", &["-b", "x"]),
            ("checkout", &["-B", "x", "origin/main"]),
            ("checkout", &["-qb", "x"]),
            ("checkout", &["-bx"]),
            ("checkout", &["--orphan", "x"]),
            ("switch", &["-c", "x"]),
            ("switch", &["--create=x"]),
            ("switch", &["--force-create", "x"]),
            ("branch", &["x"]),
            ("branch", &["-f", "x", "origin/main"]),
            ("branch", &["--track", "x", "origin/x"]),
            ("branch", &[""]),
        ];
        for (sub, args) in yes {
            assert!(creates(sub, args), "{sub} {args:?}");
        }
        let no: [(&str, &[&str]); 14] = [
            ("checkout", &["main"]),
            ("checkout", &["--", "-b"]),
            ("checkout", &[""]),
            ("switch", &["main"]),
            ("switch", &["-d", "HEAD~1"]),
            ("branch", &[]),
            ("branch", &["-a"]),
            ("branch", &["-d", "x"]),
            ("branch", &["-D", ""]),
            ("branch", &["--delete", "x"]),
            ("branch", &["-m", "x", "y"]),
            ("branch", &["--contains", "abc"]),
            ("branch", &["--format", "%(refname)"]),
            ("worktree", &["add", "../x", "-b", "x"]),
        ];
        for (sub, args) in no {
            assert!(!creates(sub, args), "{sub} {args:?}");
        }
    }

    #[test]
    fn targets_follow_the_parser() {
        // Prose: the parser saw no creating invocation, so nothing is checked.
        let prose = "cat > f <<'EOF'\ngit checkout -b x\nEOF\nbd create --body-file f";
        assert!(targets(prose, "/c", Some("")).is_empty());
        assert!(targets("bd create -d 'git branch x'", "/c", Some("")).is_empty());
        // A creating invocation is checked where it runs, or at the cwd when that is unknown.
        assert_eq!(targets("x", "/c", Some("checkout\t/r\t\t-b\tx\n")), ["/r"]);
        assert_eq!(targets("x", "/c", Some("branch\t\t\tx\n")), ["/c"]);
        assert!(targets("x", "/c", Some("branch\t/r\t\t-d\tx\n")).is_empty());
        // Opaque: the raw text decides.
        let ev = "eval 'git checkout -b x'";
        assert_eq!(targets(ev, "/c", Some("!\t/r\t\n")), ["/r"]);
        assert!(targets("eval x", "/c", Some("!\t/r\t\n")).is_empty());
        // No parser: the raw text decides, at git -C's target or the cwd.
        assert_eq!(targets("git -C /r checkout -b x", "/c", None), ["/r"]);
        assert!(targets("git checkout main", "/c", None).is_empty());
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
