//! PR state and checks through baton's forge seam (`forge.sh change-get --with checks,reviews`,
//! baton's references/forge.md), cached 60s (failures by `fetch.rs` rules). fermata never runs the
//! forge's own tool: `integration.forge` in the context picks the backend.
use crate::fetch::{FailClass, Failure, Fetch, KeyedCache, Lookup, Policy, Req};
use crate::forge::Forge;
use crate::model::{Checks, PrInfo};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const TTL: Duration = Duration::from_secs(60);
/// The prefixes of the answer "there is no such PR" (forge exit 3): an answer, not a failure.
const NO_SUCH: &str = "no such PR: ";
const NO_BRANCH_PR: &str = "no PR for branch ";

/// The forge's lowercase enum as fermata's API spells it (`open` → `OPEN`): the v1 contract.
fn upper(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(str::to_ascii_uppercase)
}

/// A forge change object (with `checks` and `reviews`) as fermata's PR. `checks.runs` holds each
/// check's latest run, oldest first, so the latest URL is the last one that has a URL.
pub fn parse_change(v: &Value) -> PrInfo {
    let mut checks = Checks::default();
    for r in v
        .pointer("/checks/runs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let url = r.get("url").and_then(Value::as_str).map(str::to_string);
        match r.get("state").and_then(Value::as_str).unwrap_or("") {
            "failing" => {
                checks.fail += 1;
                if checks.failing_url.is_none() {
                    checks.failing_url = url.clone();
                }
            }
            "pending" => checks.pending += 1,
            _ => checks.pass += 1,
        }
        if url.is_some() {
            checks.latest_url = url;
        }
    }
    let field = |k: &str| v.get(k).cloned().unwrap_or(Value::Array(vec![]));
    PrInfo {
        number: v
            .get("number")
            .map(|n| n.to_string().trim_matches('"').to_string())
            .unwrap_or_default(),
        url: v.get("url").and_then(Value::as_str).map(str::to_string),
        state: upper(v, "state").unwrap_or_default(),
        is_draft: v.get("draft").and_then(Value::as_bool).unwrap_or(false),
        review_decision: upper(v, "review_decision").filter(|d| d != "NONE"),
        checks,
        review: Some(serde_json::json!({
            "state": v.get("state").cloned().unwrap_or(Value::Null),
            "review_requests": field("review_requests"),
            "latest_reviews": field("latest_reviews"),
        })),
    }
}

/// `forge.sh change-get <sel> [--repo <repo>] --with checks,reviews`; `sel` is a number, URL,
/// or branch name.
pub fn fetch(
    forge: &Forge,
    ctx_json: &str,
    repo: Option<&str>,
    sel: &str,
) -> Result<PrInfo, String> {
    let mut args: Vec<String> = vec!["change-get".into(), sel.into()];
    if let Some(r) = repo
        && !sel.starts_with("http")
    {
        args.extend(["--repo".into(), r.into()]);
    }
    args.extend(["--with".into(), "checks,reviews".into()]);
    let no_such = if sel.starts_with("http") || sel.bytes().all(|b| b.is_ascii_digit()) {
        format!("{NO_SUCH}{sel}")
    } else {
        format!("{NO_BRANCH_PR}{sel}")
    };
    let out = forge.call(ctx_json, &args, &no_such)?;
    let v: Value = serde_json::from_str(&out).map_err(|e| format!("forge change-get JSON: {e}"))?;
    Ok(parse_change(&v))
}

/// "No such PR" is an answer, anything else is worth retrying sooner.
impl Failure for String {
    fn class(&self) -> FailClass {
        if self.starts_with(NO_SUCH) || self.starts_with(NO_BRANCH_PR) {
            FailClass::NotFound
        } else {
            FailClass::Transient
        }
    }
    /// A branch with no PR yet is the normal case, not worth a log line.
    fn quiet(&self) -> bool {
        self.starts_with(NO_BRANCH_PR)
    }
}

/// PR state per selector, by the rules in `fetch.rs`, for 60 s.
pub struct PrCache {
    pub cache: KeyedCache<PrInfo, String>,
    pub health: Option<std::sync::Arc<crate::health::Health>>,
    /// baton's forge seam; without it (baton not found) every lookup fails.
    pub forge: Option<Forge>,
    /// `repo-resolve --owner --name` answers, by context and `owner/name`: they never change.
    repos: Mutex<HashMap<(String, String), String>>,
}

impl Default for PrCache {
    fn default() -> Self {
        // pr4-: forge-shaped review data; pr3- held gh's `reviewRequests`/`latestReviews`.
        Self {
            cache: KeyedCache::new("forge change-get", "pr4"),
            health: None,
            forge: None,
            repos: Mutex::new(HashMap::new()),
        }
    }
}

impl PrCache {
    /// A URL names its repo, so it is one key whatever repo the caller has: a review task's
    /// branch and its rank lookup share the entry.
    fn key(repo: Option<&str>, sel: &str) -> String {
        if sel.starts_with("http") {
            sel.to_string()
        } else {
            format!("{}#{sel}", repo.unwrap_or(""))
        }
    }

    /// The forge's name for the repository a context names (`github.owner` plus a member repo),
    /// its host applied: `forge.sh repo-resolve --owner --name`. Falls back to `owner/name`.
    pub fn repo(&self, ctx_json: &str, owner: &str, name: &str) -> String {
        let k = (ctx_json.to_string(), format!("{owner}/{name}"));
        if let Some(r) = self.repos.lock().unwrap().get(&k) {
            return r.clone();
        }
        let args: Vec<String> = ["repo-resolve", "--owner", owner, "--name", name]
            .map(Into::into)
            .into();
        let got = self.forge.as_ref().and_then(|f| {
            let out = f.call(ctx_json, &args, "").ok()?;
            let v: Value = serde_json::from_str(&out).ok()?;
            v.get("repo")
                .and_then(Value::as_str)
                .filter(|r| !r.is_empty())
                .map(str::to_string)
        });
        match got {
            Some(r) => {
                self.repos.lock().unwrap().insert(k, r.clone());
                r
            }
            None => k.1,
        }
    }

    /// The repository a local clone's PRs live in: `forge.sh repo-resolve --dir <dir>`. None
    /// when the directory is gone or has no forge-shaped remote. Remembered per directory.
    pub fn repo_of_dir(&self, ctx_json: &str, dir: &str) -> Option<String> {
        if dir.is_empty() || !std::path::Path::new(dir).is_dir() {
            return None;
        }
        let k = (ctx_json.to_string(), format!("dir:{dir}"));
        if let Some(r) = self.repos.lock().unwrap().get(&k) {
            return Some(r.clone());
        }
        let args: Vec<String> = ["repo-resolve", "--dir", dir].map(Into::into).into();
        let out = self.forge.as_ref()?.call(ctx_json, &args, "").ok()?;
        let v: Value = serde_json::from_str(&out).ok()?;
        let r = v
            .get("repo")?
            .as_str()
            .filter(|r| !r.is_empty())?
            .to_string();
        self.repos.lock().unwrap().insert(k, r.clone());
        Some(r)
    }

    #[cfg(test)]
    pub fn seed(&self, repo: Option<&str>, sel: &str, p: PrInfo) {
        self.cache.seed("", &Self::key(repo, sel), p);
    }

    /// `ctx_json` is the context the PR is looked up for: its `integration.forge` picks the
    /// backend. The entry is shared by key whichever context asked.
    pub fn get(
        &self,
        ctx_json: &str,
        repo: Option<&str>,
        sel: &str,
        mode: impl Into<Fetch>,
    ) -> Lookup<PrInfo, String> {
        let k = Self::key(repo, sel);
        let req = Req {
            scope: "",
            label: "",
            key: &k,
            policy: Policy::from_ttl(TTL),
            fetch: mode.into(),
        };
        self.cache.get(&req, || {
            let v = match &self.forge {
                Some(f) => fetch(f, ctx_json, repo, sel),
                None => Err("baton not found".to_string()),
            };
            if let Some(h) = &self.health {
                use crate::health::Source;
                match &v {
                    // "No such PR" is an answer from the forge, not a failure of it.
                    Err(e) if e.class() == FailClass::NotFound => h.ok("", Source::Forge, &k),
                    r => h.record("", Source::Forge, &k, r),
                }
            }
            (v, String::new())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_change_object() {
        let v: Value = serde_json::from_str(
            r#"{"forge":"github","number":7,"state":"open","draft":true,"url":"u",
            "review_decision":"none","review_requests":["me"],"latest_reviews":[],
            "checks":{"state":"failing","failing":["a"],"pending":["c"],"runs":[
              {"name":"a","state":"failing","url":"f"},
              {"name":"b","state":"passing","url":"s"},
              {"name":"c","state":"pending","url":"p"},
              {"name":"d","state":"passing","url":null}]}}"#,
        )
        .unwrap();
        let p = parse_change(&v);
        assert_eq!(p.number, "7");
        assert_eq!(p.state, "OPEN");
        assert!(p.is_draft);
        assert_eq!(p.review_decision, None);
        assert_eq!((p.checks.fail, p.checks.pass, p.checks.pending), (1, 2, 1));
        assert_eq!(p.checks.failing_url.as_deref(), Some("f"));
        assert_eq!(p.checks.latest_url.as_deref(), Some("p"));
        assert_eq!(
            p.review.unwrap(),
            serde_json::json!({"state": "open", "review_requests": ["me"], "latest_reviews": []})
        );
        let mut v = v;
        v["review_decision"] = "changes_requested".into();
        v["state"] = "merged".into();
        let p = parse_change(&v);
        assert_eq!(p.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(p.state, "MERGED");
    }

    #[test]
    fn no_such_pr_is_an_answer_and_quiet_only_for_a_branch() {
        let branch = format!("{NO_BRANCH_PR}feat");
        assert_eq!(branch.class(), FailClass::NotFound);
        assert!(branch.quiet());
        let num = format!("{NO_SUCH}12");
        assert_eq!(num.class(), FailClass::NotFound);
        assert!(!num.quiet());
        assert_eq!(
            "gh is not installed".to_string().class(),
            FailClass::Transient
        );
    }

    /// The real forge.sh, its github backend's `gh` a stub: the change object is parsed, the
    /// context reaches the seam (its host names the repo), and exit 3 is the quiet "no PR for
    /// branch".
    #[test]
    fn reads_through_forge_sh() {
        let root = std::env::temp_dir().join(format!("fermata-forge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let forge = crate::forge::stub_gh(
            &root,
            r#"case "$3" in none) echo 'no pull requests found for branch "none"' >&2; exit 1 ;; esac
echo '{"number":5,"url":"https://github.com/o/r/pull/5","state":"OPEN","isDraft":false,
 "reviewDecision":"APPROVED","reviewRequests":[],"latestReviews":[],
 "statusCheckRollup":[{"name":"t","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"x"}]}'"#,
        );
        let ctx = r#"{"integration":{"forge":"github"},"github":{"host":"ghe.example"}}"#;
        let c = PrCache {
            forge: Some(forge.clone()),
            ..Default::default()
        };
        let repo = c.repo(ctx, "o", "r");
        assert_eq!(repo, "ghe.example/o/r");
        let p = c.get(ctx, Some(&repo), "feat", true).value.expect("a PR");
        assert_eq!((p.number.as_str(), p.state.as_str()), ("5", "OPEN"));
        assert_eq!(p.review_decision.as_deref(), Some("APPROVED"));
        assert_eq!(
            (p.checks.fail, p.checks.failing_url.as_deref()),
            (1, Some("x"))
        );
        let log = std::fs::read_to_string(root.join("bin/gh.log")).unwrap();
        assert!(log.contains("pr view feat --repo ghe.example/o/r"), "{log}");
        let none = fetch(&forge, ctx, Some(&repo), "none");
        assert_eq!(none.unwrap_err(), format!("{NO_BRANCH_PR}none"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
