//! baton's frontend command (`scripts/frontend.sh`, baton's references/frontend.md): the one
//! baton surface fermata calls. Everything fermata shows comes from the state directory
//! (`state.rs`, `core.rs`); this is for the rest: a refresh, what the user typed, the command
//! that reopens a session. fermata never runs the tracker, the forge or an agent's own CLI.
use crate::util::{CmdOutput, run_cmd};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const FRONTEND_TIMEOUT: Duration = Duration::from_secs(20);

/// The interface number (`frontend.sh version`'s `frontend`) this fermata is written for.
pub const FRONTEND: u64 = 1;

/// Locate baton: harness env → locate pointer → install record → newest cached, then the dev
/// clone unless it is older than what those found (baton's references/locating-baton.md).
pub fn locate_baton() -> Option<PathBuf> {
    let ok = |p: &Path| p.join("scripts").is_dir();
    if let Ok(r) = std::env::var("CLAUDE_PLUGIN_ROOT") {
        let p = PathBuf::from(r);
        if ok(&p) {
            return Some(p);
        }
    }
    let home = dirs::home_dir()?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let bp = std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".claude"))
        .join("plugins");
    let installed = from_pointer(&config.join("baton/root"))
        .filter(|p| ok(p))
        .or_else(|| from_install_record(&bp.join("installed_plugins.json")).filter(|p| ok(p)))
        .or_else(|| newest_cached(&bp.join("cache/maestro/baton")).filter(|p| ok(p)));
    let dev = home.join("code/maestro/baton");
    prefer_dev(ok(&dev).then_some(dev), installed)
}

/// The dev clone wins over the installed copy unless its version is older: a clone left behind
/// `main` would otherwise run an older baton than the one installed. Nothing installed → the
/// clone; a clone with no version loses to an install that has one.
fn prefer_dev(dev: Option<PathBuf>, installed: Option<PathBuf>) -> Option<PathBuf> {
    let (Some(d), Some(i)) = (&dev, &installed) else {
        return dev.or(installed);
    };
    match (plugin_version(i), plugin_version(d)) {
        (None, _) => dev,
        (Some(_), None) => installed,
        (Some(iv), Some(dv)) if version_key(&dv) >= version_key(&iv) => dev,
        _ => installed,
    }
}

fn plugin_version(root: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".claude-plugin/plugin.json")).ok()?,
    )
    .ok()?;
    Some(v.get("version")?.as_str()?.to_string()).filter(|s| !s.is_empty())
}

/// The path an agent installer wrote to baton's locate pointer file, if any.
fn from_pointer(path: &Path) -> Option<PathBuf> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim_end_matches(['\n', '\r']);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

fn from_install_record(path: &Path) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let arr = v.get("plugins")?.get("baton@maestro")?.as_array()?;
    let pick = arr
        .iter()
        .find(|e| e.get("scope").and_then(|s| s.as_str()) == Some("user"))
        .or_else(|| arr.first())?;
    Some(PathBuf::from(pick.get("installPath")?.as_str()?))
}

fn version_key(s: &str) -> Vec<u64> {
    s.split(['.', '-'])
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

fn newest_cached(dir: &Path) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort_by_key(|p| version_key(&p.file_name().unwrap_or_default().to_string_lossy()));
    v.pop()
}

/// `frontend.sh [--context <name>] <args>`, run from a neutral directory, and refused unless
/// that baton's interface number is the one fermata was written for (`checked`). Exit 3 reads
/// as "not found", 4 as "unsupported verb", 5 as "no such context"; anything else carries stderr.
pub fn call(baton: &Path, context: Option<&str>, args: &[&str]) -> Result<CmdOutput> {
    checked(baton, false)?;
    raw_call(baton, context, args)
}

fn raw_call(baton: &Path, context: Option<&str>, args: &[&str]) -> Result<CmdOutput> {
    let mut a = vec![
        baton
            .join("scripts/frontend.sh")
            .to_string_lossy()
            .into_owned(),
    ];
    if let Some(c) = context {
        a.extend(["--context".into(), c.into()]);
    }
    a.extend(args.iter().map(|s| s.to_string()));
    let out = run_cmd(
        "bash",
        &a,
        Some(&std::env::temp_dir()),
        &[],
        None,
        FRONTEND_TIMEOUT,
    )?;
    // The verb and its id: what follows may be text the user typed.
    let what = args[..args.len().min(2)].join(" ");
    match out.status {
        Some(0) => Ok(out),
        Some(3) => bail!("not found: {what}"),
        Some(4) => bail!("unsupported verb: {}", args.first().copied().unwrap_or("")),
        Some(5) => bail!("no such context: {}", context.unwrap_or("")),
        _ => bail!("frontend {what}: {}", out.stderr.trim()),
    }
}

/// What `frontend.sh version` says.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Version {
    pub frontend: u64,
    #[serde(default)]
    pub baton: String,
    #[serde(default)]
    pub verbs: Vec<String>,
}

/// What each baton's `frontend.sh version` answered, kept for the life of the process. A call
/// that failed outright is not kept, so it is asked again next time.
static VERSIONS: Mutex<Option<HashMap<PathBuf, Version>>> = Mutex::new(None);

/// `frontend.sh version`, asked once per baton (again when `force`), refused unless its
/// interface number is the one fermata was written for. Every other verb is gated on it.
pub fn checked(baton: &Path, force: bool) -> Result<Version> {
    let known = (!force)
        .then(|| VERSIONS.lock().unwrap().as_ref()?.get(baton).cloned())
        .flatten();
    let v = match known {
        Some(v) => v,
        None => {
            let out = raw_call(baton, None, &["version"])?;
            let v = parse_version(&out.stdout)?;
            let mut m = VERSIONS.lock().unwrap();
            m.get_or_insert_with(HashMap::new)
                .insert(baton.to_path_buf(), v.clone());
            v
        }
    };
    require(baton, v)
}

fn parse_version(json: &str) -> Result<Version> {
    serde_json::from_str(json.trim())
        .map_err(|e| anyhow::anyhow!("frontend.sh version: bad JSON: {e}"))
}

#[cfg(test)]
fn check_version(baton: &Path, json: &str) -> Result<Version> {
    require(baton, parse_version(json)?)
}

fn require(baton: &Path, v: Version) -> Result<Version> {
    if v.frontend != FRONTEND {
        bail!(
            "baton {} at {} speaks frontend interface {}; this fermata needs {FRONTEND}",
            v.baton,
            baton.display(),
            v.frontend
        );
    }
    Ok(v)
}

/// Ask baton to read the tracker and the forge again: the whole context, or one task. It runs in
/// the background (rate-limited by baton); the result arrives as the state files change.
pub fn refresh(baton: &Path, context: &str, task: Option<&str>) -> Result<String> {
    let mut args = vec!["refresh"];
    if let Some(t) = task {
        args.extend(["--task", t]);
    }
    let out = call(baton, Some(context), &args)?;
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap_or_default();
    Ok(match v.get("result").and_then(|r| r.as_str()) {
        Some("throttled") => format!(
            "refreshed recently; next after {}",
            v.get("next_after").and_then(|n| n.as_str()).unwrap_or("?")
        ),
        Some(r) => r.to_string(),
        None => "asked".into(),
    })
}

/// The command line that reopens agent session `id` in `dir` (`frontend.sh resume-argv`):
/// fermata knows no agent's command line. `context` is the context's name, for its settings.
pub fn resume_command(
    baton: &Path,
    context: Option<&str>,
    agent: &str,
    id: &str,
    dir: &str,
) -> Result<String> {
    let args = [
        "resume-argv",
        id,
        "--agent",
        agent,
        "--dir",
        dir,
        "--format",
        "sh",
    ];
    let out = call(baton, context, &args)?;
    let line = out.stdout.trim();
    anyhow::ensure!(
        !line.is_empty() && !line.contains('\n'),
        "frontend.sh resume-argv: unexpected output"
    );
    Ok(line.to_string())
}

/// The tmux session names baton gives the task in `worktree` (current, then legacy), from
/// `frontend.sh session-names`. Empty when it is not a baton worktree.
pub fn session_names(baton: &Path, worktree: &str) -> Vec<String> {
    match call(baton, None, &["session-names", "--worktree", worktree]) {
        Ok(o) => parse_session_names(&o.stdout),
        Err(_) => vec![],
    }
}

fn parse_session_names(json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return vec![];
    };
    v.get("names")
        .and_then(|n| n.as_array())
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().filter(|s| !s.is_empty()))
        .map(String::from)
        .collect()
}

/// A decision to pose.
pub struct NewDecision<'a> {
    /// `d` + hex, minted by the caller so that a repeated try cannot pose it twice.
    pub id: &'a str,
    pub question: &'a str,
    pub options: &'a [String],
    /// 1-based.
    pub rec: Option<usize>,
    pub by: &'a str,
}

/// The writes fermata makes on the user's behalf, through baton: `note` and `reply` (your
/// input), and `decide` and `resolve` (questions a session asks in its own pane, see
/// `prompts`). They reach the screen when baton writes the state files, never directly.
pub trait Frontend: Send + Sync {
    fn note(&self, id: &str, text: &str) -> Result<()>;
    /// Your input on one decision: `kind` is `answer` or `question`.
    fn reply(&self, id: &str, did: &str, kind: &str, text: &str) -> Result<()>;
    /// Pose a decision under an id the caller minted.
    fn decide(&self, id: &str, d: &NewDecision) -> Result<()>;
    fn resolve(&self, id: &str, did: &str, outcome: &str, by: &str) -> Result<()>;
}

/// `frontend.sh --context <name> <verb>`.
pub struct ShellFrontend {
    pub baton: PathBuf,
    pub context: String,
}

impl ShellFrontend {
    pub fn new(baton: &Path, context: &str) -> Self {
        Self {
            baton: baton.to_path_buf(),
            context: context.to_string(),
        }
    }

    fn call(&self, args: &[&str]) -> Result<()> {
        call(&self.baton, Some(&self.context), args).map(|_| ())
    }
}

impl Frontend for ShellFrontend {
    fn note(&self, id: &str, text: &str) -> Result<()> {
        self.call(&["note", id, "--text", text])
    }

    fn reply(&self, id: &str, did: &str, kind: &str, text: &str) -> Result<()> {
        self.call(&[
            "reply", id, did, "--kind", kind, "--text", text, "--by", "user", "--via", "fermata",
        ])
    }

    fn decide(&self, id: &str, d: &NewDecision) -> Result<()> {
        let rec = d.rec.map(|n| n.to_string());
        let mut args = vec!["decide", id, "--id", d.id, "--question", d.question];
        for o in d.options {
            args.extend(["--option", o]);
        }
        if let Some(r) = &rec {
            args.extend(["--rec", r]);
        }
        args.extend(["--by", d.by]);
        self.call(&args)
    }

    fn resolve(&self, id: &str, did: &str, outcome: &str, by: &str) -> Result<()> {
        self.call(&["resolve", id, did, "--outcome", outcome, "--by", by])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_pointer_reads_one_path() {
        let d = std::env::temp_dir().join(format!("fermata-pointer-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("root");
        std::fs::write(&f, "/opt/baton install\n").unwrap();
        assert_eq!(from_pointer(&f), Some(PathBuf::from("/opt/baton install")));
        std::fs::write(&f, "").unwrap();
        assert_eq!(from_pointer(&f), None);
        assert_eq!(from_pointer(&d.join("missing")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn session_names_current_then_legacy() {
        let j = r#"{"names":["slug-x-1","","baton-x-1-slug"]}"#;
        assert_eq!(parse_session_names(j), vec!["slug-x-1", "baton-x-1-slug"]);
        assert_eq!(parse_session_names(r#"{"names":[]}"#), Vec::<String>::new());
        assert!(parse_session_names("not json").is_empty());
    }

    #[test]
    fn the_interface_number_is_checked() {
        let b = Path::new("/b");
        let v = check_version(b, r#"{"frontend":1,"baton":"0.50.0","verbs":["version"]}"#);
        assert_eq!(v.unwrap().baton, "0.50.0");
        let e = check_version(b, r#"{"frontend":2,"baton":"9.0.0"}"#).unwrap_err();
        assert!(e.to_string().contains("needs 1"), "{e}");
        assert!(check_version(b, "nope").is_err());
    }

    /// A fake baton whose `frontend.sh` logs each verb and reports interface `n`.
    fn fake_baton(tag: &str, n: u64) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fermata-gate-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        let sh = format!(
            "[ \"$1\" = --context ] && shift 2\necho \"$1\" >>'{log}'\n\
             [ \"$1\" = version ] && echo '{{\"frontend\":{n},\"baton\":\"9.9.9\"}}'\n\
             [ \"$1\" = session-names ] && echo '{{\"names\":[\"s-1\"]}}'\nexit 0\n",
            log = d.join("log").display()
        );
        std::fs::write(d.join("scripts/frontend.sh"), sh).unwrap();
        d
    }

    fn logged(d: &Path) -> Vec<String> {
        let s = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        s.lines().map(String::from).collect()
    }

    #[test]
    fn every_verb_is_refused_against_another_interface() {
        let b = fake_baton("other", FRONTEND + 1);
        let f = ShellFrontend::new(&b, "work");
        let d = NewDecision {
            id: "d1",
            question: "q",
            options: &[],
            rec: None,
            by: "session",
        };
        let errs = [
            f.note("t-1", "hi").unwrap_err(),
            f.reply("t-1", "d1", "answer", "yes").unwrap_err(),
            f.decide("t-1", &d).unwrap_err(),
            f.resolve("t-1", "d1", "yes", "user").unwrap_err(),
            refresh(&b, "work", None).unwrap_err(),
            resume_command(&b, Some("work"), "claude", "s", "/w").unwrap_err(),
        ];
        for e in &errs {
            assert!(e.to_string().contains("needs 1"), "{e}");
        }
        assert!(session_names(&b, "/w").is_empty());
        assert_eq!(
            logged(&b),
            vec!["version"],
            "asked once, nothing else called"
        );
        assert!(checked(&b, true).is_err());
        assert_eq!(
            logged(&b),
            vec!["version", "version"],
            "a forced check asks again"
        );
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn the_right_interface_lets_verbs_through() {
        let b = fake_baton("same", FRONTEND);
        let f = ShellFrontend::new(&b, "work");
        f.note("t-1", "hi").unwrap();
        assert_eq!(session_names(&b, "/w"), vec!["s-1"]);
        assert_eq!(logged(&b), vec!["version", "note", "session-names"]);
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn dev_clone_loses_only_when_older() {
        let d = std::env::temp_dir().join(format!("fermata-devpick-{}", std::process::id()));
        let (dev, inst) = (d.join("dev"), d.join("inst"));
        let ver = |p: &Path, v: Option<&str>| {
            let f = p.join(".claude-plugin/plugin.json");
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            match v {
                Some(v) => std::fs::write(&f, format!(r#"{{"version":"{v}"}}"#)).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&f);
                }
            }
        };
        let pick = || prefer_dev(Some(dev.clone()), Some(inst.clone()));
        ver(&inst, Some("0.43.0"));
        ver(&dev, Some("0.42.9"));
        assert_eq!(pick(), Some(inst.clone()), "older clone is skipped");
        ver(&dev, Some("0.43.0"));
        assert_eq!(pick(), Some(dev.clone()), "equal versions go to the clone");
        ver(&dev, Some("0.100.0"));
        assert_eq!(pick(), Some(dev.clone()), "numeric, not text, order");
        ver(&dev, None);
        assert_eq!(pick(), Some(inst.clone()), "unversioned clone loses");
        ver(&inst, None);
        assert_eq!(pick(), Some(dev.clone()), "nothing to compare: the clone");
        assert_eq!(prefer_dev(Some(dev.clone()), None), Some(dev.clone()));
        assert_eq!(prefer_dev(None, Some(inst.clone())), Some(inst.clone()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn versions_sort_numerically() {
        let d = std::env::temp_dir().join(format!("fermata-vtest-{}", std::process::id()));
        for v in ["0.9.0", "0.16.2", "0.10.1"] {
            std::fs::create_dir_all(d.join(v)).unwrap();
        }
        assert_eq!(newest_cached(&d).unwrap().file_name().unwrap(), "0.16.2");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn install_record_prefers_user_scope() {
        let d = std::env::temp_dir().join(format!("fermata-irec-{}.json", std::process::id()));
        std::fs::write(
            &d,
            r#"{"plugins":{"baton@maestro":[{"scope":"project","installPath":"/p"},{"scope":"user","installPath":"/u"}]}}"#,
        )
        .unwrap();
        assert_eq!(from_install_record(&d), Some(PathBuf::from("/u")));
        std::fs::remove_file(&d).unwrap();
    }
}
