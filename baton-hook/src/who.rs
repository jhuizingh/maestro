//! Which context and task a session belongs to, resolved once per session and cached.
//!
//! Resolving needs `resolve-context.sh` (bash, yq, jq), too slow for every tool call. The answer is
//! worked out at `SessionStart` (or the first event without one) and kept in a marker under
//! `baton/hook/who/`, which is baton's own and not part of the state contract.

use crate::agent::Agent;
use crate::proc::{git, run as run_prog, script};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A session baton tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    pub context: String,
    /// `home` or `worker`.
    pub role: String,
    pub leaf: Option<String>,
    /// `task` or `review`, from the identity carrier.
    pub kind: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub launch_dir: String,
}

impl Who {
    fn to_json(&self) -> Value {
        json!({"context": self.context, "role": self.role, "leaf": self.leaf, "kind": self.kind,
               "branch": self.branch, "worktree": self.worktree, "launch_dir": self.launch_dir})
    }

    fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Who {
            context: s("context")?,
            role: s("role")?,
            leaf: s("leaf"),
            kind: s("kind").unwrap_or_else(|| "task".into()),
            branch: s("branch"),
            worktree: s("worktree"),
            launch_dir: s("launch_dir").unwrap_or_default(),
        })
    }
}

fn marker_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("baton/hook/who"))
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The cached answer: `Some(Some(who))` tracked, `Some(None)` known not to be, `None` not cached.
pub fn cached(session: &str) -> Option<Option<Who>> {
    if !safe_id(session) {
        return Some(None);
    }
    let text = std::fs::read_to_string(marker_dir()?.join(session)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Some(Who::from_json(&v))
}

/// Cache the answer for later events of this session, and sweep markers over 14 days old.
pub fn remember(session: &str, who: Option<&Who>) {
    let Some(dir) = marker_dir().filter(|_| safe_id(session)) else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let body = who
        .map(Who::to_json)
        .unwrap_or_else(|| json!({"none": true}));
    let tmp = dir.join(format!(".{session}.{}", std::process::id()));
    if std::fs::write(&tmp, body.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(session));
    }
    let old = std::time::Duration::from_secs(14 * 86400);
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|a| a > old));
        if stale {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The identity carrier of the worktree at `dir`: `key=value` lines in its git dir.
fn carrier(dir: &Path) -> Option<std::collections::HashMap<String, String>> {
    let gd = git(dir, &["rev-parse", "--absolute-git-dir"])?;
    let text = std::fs::read_to_string(Path::new(&gd).join("baton-identity")).ok()?;
    Some(
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect(),
    )
}

/// Work out who a session is from the directory it was launched in. `None`: not a baton session
/// (outside every context, or only matched by the default context), which gets no state.
pub fn resolve(agent: Agent, baton: &Path, payload: &Value) -> Option<Who> {
    let dir = agent.session_dir().or_else(|| {
        payload
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    })?;
    resolve_dir(baton, &dir)
}

/// Who a session launched in `dir` is: the same answer whether asked at launch or by its hook.
pub fn resolve_dir(baton: &Path, dir: &Path) -> Option<Who> {
    let dir = dir.to_path_buf();
    let ctx_raw = run_prog(&script(baton, "resolve-context.sh")?, &[], Some(&dir), None)?;
    let ctx: Value = serde_json::from_str(&ctx_raw).ok()?;
    if ctx.get("_match").and_then(Value::as_str) == Some("default") {
        return None;
    }
    let context = ctx.get("name").and_then(Value::as_str)?.to_string();
    if !baton_state::paths::valid_context(&context) {
        return None;
    }
    let launch_dir = dir.to_string_lossy().into_owned();
    let id = carrier(&dir);
    let leaf = id
        .as_ref()
        .and_then(|c| c.get("leaf"))
        .filter(|l| !l.is_empty())
        .cloned();
    match leaf {
        Some(leaf) => {
            let c = id.unwrap_or_default();
            let get = |k: &str| c.get(k).filter(|v| !v.is_empty()).cloned();
            Some(Who {
                context,
                role: "worker".into(),
                leaf: Some(leaf),
                kind: get("kind").unwrap_or_else(|| "task".into()),
                branch: get("branch").or_else(|| git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"])),
                worktree: git(&dir, &["rev-parse", "--show-toplevel"]),
                launch_dir,
            })
        }
        None if crate::session_start::is_home(&dir, &ctx) => Some(Who {
            context,
            role: "home".into(),
            leaf: None,
            kind: "task".into(),
            branch: None,
            worktree: None,
            launch_dir,
        }),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_marker_json() {
        let w = Who {
            context: "jbh".into(),
            role: "worker".into(),
            leaf: Some("jbh-1".into()),
            kind: "review".into(),
            branch: Some("b".into()),
            worktree: Some("/w".into()),
            launch_dir: "/w".into(),
        };
        assert_eq!(Who::from_json(&w.to_json()), Some(w));
        assert_eq!(Who::from_json(&json!({"none": true})), None);
        assert!(!safe_id("../x") && !safe_id("") && safe_id("sess_ab-1"));
    }
}
