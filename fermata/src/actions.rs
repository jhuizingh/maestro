//! Session actions: describe, close, reopen, snapshot save/restore, and the minute's cleanup.
//! Live effects go through `System` so tests (and --dry-run) never touch real processes.
use crate::log;
use crate::model::Session;
use crate::panes::{self, PaneTable, Use};
use crate::store::{Store, valid_id};
use crate::util::run_cmd;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Everything that reaches outside the session records.
pub trait System: Send + Sync {
    /// Process name of `pid`, or None if it is not running (or `ps` failed).
    fn process_name(&self, pid: i64) -> Option<String>;
    /// Whether a process with this pid exists, by `kill(pid, 0)`: no subprocess to fail.
    fn pid_exists(&self, pid: i64) -> bool;
    /// SIGTERM, wait up to 2s, then SIGKILL. True when the process is gone.
    fn kill_pid(&self, pid: i64) -> bool;
    /// Every tmux pane and the pid → ppid map, read fresh (destructive callers need that).
    fn pane_table(&self) -> Result<PaneTable>;
    /// `pane_id` is the stable `%NN` from `panes::resolve`, never a recorded address.
    fn kill_pane(&self, pane_id: &str) -> Result<()>;
    fn tmux_session_exists(&self, name: &str) -> bool;
    /// Run `cmd` in `dir`: a new window in `session` if it exists, else a new detached session.
    fn launch(&self, session: &str, dir: &str, cmd: &str) -> Result<()>;
    /// Run a user-configured command line with `sh -c` (`FERMATA_RELAUNCH`).
    fn sh(&self, cmd: &str) -> Result<()>;
    /// The command that reopens session `id` of `agent` in `dir`: baton's `resume-argv`.
    fn resume_cmd(&self, agent: &str, context: &str, id: &str, dir: &str) -> Result<String>;
}

pub struct RealSystem;

pub fn tmux(args: &[&str]) -> Result<String> {
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let out = run_cmd("tmux", &a, None, &[], None, Duration::from_secs(5))?;
    if !out.ok() {
        bail!("tmux {}: {}", args[0], out.stderr.trim());
    }
    Ok(out.stdout)
}

impl System for RealSystem {
    fn process_name(&self, pid: i64) -> Option<String> {
        let out = run_cmd(
            "ps",
            &["-p".into(), pid.to_string(), "-o".into(), "comm=".into()],
            None,
            &[],
            None,
            Duration::from_secs(2),
        )
        .ok()?;
        let n = out.stdout.trim().to_string();
        (out.ok() && !n.is_empty()).then_some(n)
    }

    fn pid_exists(&self, pid: i64) -> bool {
        let Ok(p) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only checks that the pid exists; EPERM means it does.
        p > 0
            && (unsafe { libc::kill(p, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }

    fn kill_pid(&self, pid: i64) -> bool {
        let sig = |s: &str| {
            run_cmd(
                "kill",
                &[format!("-{s}"), pid.to_string()],
                None,
                &[],
                None,
                Duration::from_secs(2),
            )
            .map(|o| o.ok())
            .unwrap_or(false)
        };
        sig("TERM");
        for _ in 0..20 {
            if self.process_name(pid).is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        sig("KILL");
        std::thread::sleep(Duration::from_millis(100));
        self.process_name(pid).is_none()
    }

    fn pane_table(&self) -> Result<PaneTable> {
        panes::real_table(std::time::Duration::ZERO)
    }

    fn kill_pane(&self, pane_id: &str) -> Result<()> {
        tmux(&["kill-pane", "-t", pane_id]).map(|_| ())
    }

    fn tmux_session_exists(&self, name: &str) -> bool {
        tmux(&["has-session", "-t", &format!("={name}")]).is_ok()
    }

    fn launch(&self, session: &str, dir: &str, cmd: &str) -> Result<()> {
        if self.tmux_session_exists(session) {
            tmux(&["new-window", "-t", &format!("={session}:"), "-c", dir, cmd]).map(|_| ())
        } else {
            tmux(&["new-session", "-d", "-s", session, "-c", dir, cmd]).map(|_| ())
        }
    }

    fn sh(&self, cmd: &str) -> Result<()> {
        let a = ["-c".to_string(), cmd.to_string()];
        let out = run_cmd("sh", &a, None, &[], None, Duration::from_secs(60))?;
        if !out.ok() {
            bail!("{}", out.stderr.trim());
        }
        Ok(())
    }

    fn resume_cmd(&self, agent: &str, context: &str, id: &str, dir: &str) -> Result<String> {
        let baton =
            crate::baton::locate_baton().ok_or_else(|| anyhow::anyhow!("baton not found"))?;
        // Without the context the backend misses its own settings, but can still resume.
        let ctx = (!context.is_empty())
            .then(|| crate::baton::resolve_context(&baton, context).ok())
            .flatten();
        crate::baton::resume_command(&baton, ctx.as_deref(), agent, id, dir)
    }
}

/// Records what it would do; used for --dry-run and in tests.
#[derive(Default)]
pub struct FakeSystem {
    pub calls: Mutex<Vec<String>>,
    pub procs: Mutex<std::collections::HashMap<i64, String>>,
    pub sessions: Mutex<std::collections::HashSet<String>>,
    pub panes: Mutex<PaneTable>,
}

impl FakeSystem {
    fn rec(&self, s: String) {
        log::warn(format!("dry-run {s}"));
        self.calls.lock().unwrap().push(s);
    }
}

impl System for FakeSystem {
    fn process_name(&self, pid: i64) -> Option<String> {
        self.procs.lock().unwrap().get(&pid).cloned()
    }
    fn pid_exists(&self, pid: i64) -> bool {
        self.procs.lock().unwrap().contains_key(&pid)
    }
    fn kill_pid(&self, pid: i64) -> bool {
        self.rec(format!("kill {pid}"));
        self.procs.lock().unwrap().remove(&pid);
        true
    }
    fn pane_table(&self) -> Result<PaneTable> {
        Ok(self.panes.lock().unwrap().clone())
    }
    fn kill_pane(&self, pane_id: &str) -> Result<()> {
        self.rec(format!("kill-pane {pane_id}"));
        Ok(())
    }
    fn tmux_session_exists(&self, name: &str) -> bool {
        self.sessions.lock().unwrap().contains(name)
    }
    fn launch(&self, session: &str, dir: &str, cmd: &str) -> Result<()> {
        self.rec(format!("launch {session} {dir} {cmd}"));
        Ok(())
    }
    fn sh(&self, cmd: &str) -> Result<()> {
        self.rec(format!("sh {cmd}"));
        Ok(())
    }
    fn resume_cmd(&self, agent: &str, _: &str, id: &str, dir: &str) -> Result<String> {
        Ok(format!("env BATON_SESSION_DIR={dir} {agent}-resume {id}"))
    }
}

/// --dry-run: real read-only probes (ps, has-session), recorded no-ops for everything else.
#[derive(Default)]
pub struct DryRunSystem {
    pub rec: FakeSystem,
}

impl System for DryRunSystem {
    fn process_name(&self, pid: i64) -> Option<String> {
        RealSystem.process_name(pid)
    }
    fn pid_exists(&self, pid: i64) -> bool {
        RealSystem.pid_exists(pid)
    }
    fn kill_pid(&self, pid: i64) -> bool {
        self.rec.kill_pid(pid);
        false
    }
    fn pane_table(&self) -> Result<PaneTable> {
        RealSystem.pane_table()
    }
    fn kill_pane(&self, pane_id: &str) -> Result<()> {
        self.rec.kill_pane(pane_id)
    }
    fn tmux_session_exists(&self, name: &str) -> bool {
        RealSystem.tmux_session_exists(name)
    }
    fn launch(&self, session: &str, dir: &str, cmd: &str) -> Result<()> {
        self.rec.launch(session, dir, cmd)
    }
    fn sh(&self, cmd: &str) -> Result<()> {
        self.rec.sh(cmd)
    }
    fn resume_cmd(&self, agent: &str, context: &str, id: &str, dir: &str) -> Result<String> {
        RealSystem.resume_cmd(agent, context, id, dir)
    }
}

/// Reads the live sessions; a seam so tests choose them.
pub type Live = Box<dyn Fn() -> Vec<Session> + Send + Sync>;

pub struct Actions {
    pub store: Store,
    pub live: Live,
    /// `FERMATA_RELAUNCH`: how to start a session whose tmux session is gone (see `relaunch`).
    pub relaunch: Option<String>,
    pub sys: Arc<dyn System>,
    /// When true, JSON files are not written either.
    pub dry_run: bool,
}

/// Whether a process name is an agent's: guards a kill against pid reuse.
fn is_agent(name: &str) -> bool {
    ["claude", "node", "kiro"].iter().any(|a| name.contains(a))
}

/// Single-quote `s` for `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Fill `{session}`, `{worktree}` and `{session_id}` in a relaunch template, each shell-quoted.
pub fn fill_relaunch(tpl: &str, session: &str, worktree: &str, id: &str) -> String {
    tpl.replace("{session_id}", &sh_quote(id))
        .replace("{session}", &sh_quote(session))
        .replace("{worktree}", &sh_quote(worktree))
}

/// One live session in a snapshot. Field names match ccmon's snapshots, which still restore.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SnapEntry {
    /// The session's agent; older snapshots have none, and were all Claude Code.
    #[serde(default = "claude_code")]
    pub agent: String,
    #[serde(default)]
    pub context: String,
    pub tmux_session: String,
    pub worktree: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub last_activity: Option<String>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SnapFile {
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub sessions: Vec<SnapEntry>,
}

fn claude_code() -> String {
    "claude-code".into()
}

/// `cmd` inside a login shell that stays open afterwards.
pub fn in_shell(cmd: &str) -> String {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    format!(
        "{shell} -lc {}",
        sh_quote(&format!("{cmd}; exec {shell} -l"))
    )
}

/// What a session needs to be relaunched.
pub struct Relaunch<'a> {
    pub name: &'a str,
    pub worktree: &'a str,
    pub id: &'a str,
    pub agent: &'a str,
    pub context: &'a str,
}

/// The minute's cleanup: sync mirrored questions, prune old deliveries and turn records.
pub fn cleanup(store: &Store, dry_run: bool) -> Result<Vec<String>> {
    if dry_run {
        return Ok(vec![
            "dry-run: would sync prompts and prune old records".into(),
        ]);
    }
    let mut out = crate::prompts::sync_real(store, true)?;
    let n = crate::delivery::prune(store);
    if n > 0 {
        out.push(format!("pruned {n} delivery record(s)"));
    }
    let n = crate::turns::prune(store);
    if n > 0 {
        out.push(format!("pruned {n} turn record(s)"));
    }
    Ok(out)
}

impl Actions {
    pub fn new(dry_run: bool) -> Self {
        Self {
            store: Store::open(),
            live: Box::new(crate::sessions::live_sessions),
            relaunch: std::env::var("FERMATA_RELAUNCH")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            sys: if dry_run {
                Arc::new(DryRunSystem::default())
            } else {
                Arc::new(RealSystem)
            },
            dry_run,
        }
    }

    /// Name the session (fermata's own label), or clear its name.
    pub fn describe(&self, s: &Session, desc: &str) -> Result<String> {
        if !valid_id(&s.session_id) {
            bail!("bad session id {:?}", s.session_id);
        }
        if self.dry_run {
            log::warn(format!("dry-run describe {}: {desc}", s.session_id));
            return Ok(format!(
                "dry-run: would set description of {}",
                s.session_id
            ));
        }
        self.store.set_name(&s.session_id, desc)?;
        Ok(format!("description set for {}", short(&s.session_id)))
    }

    /// Kill the session's agent and, optionally, its pane. Its state file then says it ended
    /// (or its dead pid does), which moves it to the closed list.
    pub fn close(&self, s: &Session, kill_pane: bool) -> Result<String> {
        if s.closed {
            bail!("already closed");
        }
        if !valid_id(&s.session_id) {
            bail!("bad session id {:?}", s.session_id);
        }
        let mut parts = vec![];
        // Resolve the pane while the agent still runs in it: afterwards there is no pid to match.
        let pane = kill_pane.then(|| {
            match s.claude_pid.and_then(|p| self.sys.process_name(p)) {
                Some(n) if is_agent(&n) => {}
                _ => bail!("the agent is not running, so its pane cannot be identified"),
            }
            panes::resolve(&self.sys.pane_table()?, s, Use::Destroy)
        });
        match s.claude_pid {
            Some(pid) => match self.sys.process_name(pid) {
                Some(n) if is_agent(&n) => {
                    if self.dry_run {
                        self.sys.kill_pid(pid);
                        parts.push(format!("would kill {pid} ({n})"));
                    } else if self.sys.kill_pid(pid) {
                        parts.push(format!("killed {pid}"));
                    } else {
                        parts.push(format!("{pid} still running"));
                    }
                }
                Some(n) => parts.push(format!("pid {pid} is {n:?}, not an agent; left alone")),
                None => parts.push(format!("pid {pid} not running")),
            },
            None => parts.push("no pid recorded".into()),
        }
        match pane {
            Some(Ok(p)) => match self.sys.kill_pane(&p.id) {
                Ok(()) if self.dry_run => parts.push(format!("would close pane {}", p.label())),
                Ok(()) => parts.push(format!("pane {} closed", p.label())),
                Err(e) => parts.push(format!("pane: {e}")),
            },
            Some(Err(e)) => parts.push(format!("pane left open: {e}")),
            None => {}
        }
        Ok(parts.join("; "))
    }

    /// Start the agent's resume command in `worktree`: a new window when tmux session `name`
    /// exists, else `FERMATA_RELAUNCH` if set, else a new detached session called `name`.
    /// Returns how it was launched.
    fn relaunch(&self, r: &Relaunch) -> Result<String> {
        let agent = if r.agent.is_empty() {
            "claude-code"
        } else {
            r.agent
        };
        let resume = || -> Result<String> {
            Ok(in_shell(
                &self.sys.resume_cmd(agent, r.context, r.id, r.worktree)?,
            ))
        };
        if self.sys.tmux_session_exists(r.name) {
            self.sys.launch(r.name, r.worktree, &resume()?)?;
            return Ok(format!("new window in tmux {}", r.name));
        }
        match &self.relaunch {
            Some(tpl) => {
                self.sys.sh(&fill_relaunch(tpl, r.name, r.worktree, r.id))?;
                Ok(format!("FERMATA_RELAUNCH for {}", r.name))
            }
            None => {
                self.sys.launch(r.name, r.worktree, &resume()?)?;
                Ok(format!("new session {}", r.name))
            }
        }
    }

    /// Relaunch a closed session through its agent's resume command.
    pub fn reopen(&self, s: &Session) -> Result<String> {
        if !valid_id(&s.session_id) {
            bail!("bad session id");
        }
        if s.worktree.is_empty() || !Path::new(&s.worktree).is_dir() {
            bail!("worktree {:?} is gone", s.worktree);
        }
        let name = s
            .tmux_session
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("resume-{}", short(&s.session_id)));
        let how = self.relaunch(&Relaunch {
            name: &name,
            worktree: &s.worktree,
            id: &s.session_id,
            agent: &s.agent,
            context: &s.context,
        })?;
        Ok(format!(
            "{}reopened {} ({how})",
            if self.dry_run {
                "dry-run: would have "
            } else {
                ""
            },
            short(&s.session_id)
        ))
    }

    fn snap_dir(&self) -> PathBuf {
        self.store.root.join("snapshots")
    }

    /// Every live session whose agent still runs and that has a worktree and tmux session.
    pub fn snapshot_entries(&self) -> Vec<SnapEntry> {
        (self.live)()
            .into_iter()
            .filter(|s| {
                s.claude_pid.is_some_and(|p| {
                    self.sys.pid_exists(p) && self.sys.process_name(p).is_none_or(|n| is_agent(&n))
                })
            })
            .filter_map(|s| {
                let tmux_session = s.tmux_session.filter(|t| !t.is_empty())?;
                (!s.worktree.is_empty()).then_some(SnapEntry {
                    agent: s.agent,
                    context: s.context,
                    tmux_session,
                    worktree: s.worktree,
                    branch: s.branch,
                    session_id: Some(s.session_id),
                    status: Some(s.status),
                    last_activity: s.last_activity,
                })
            })
            .collect()
    }

    /// Write `snapshots/<UTC time>.json` and a copy as `snapshots/latest.json` under the store root.
    pub fn snapshot_save(&self) -> Result<String> {
        let sessions = self.snapshot_entries();
        if sessions.is_empty() {
            return Ok("no live sessions to snapshot".into());
        }
        let n = sessions.len();
        if self.dry_run {
            return Ok(format!("dry-run: would snapshot {n} session(s)"));
        }
        let now = chrono::Utc::now();
        let file = SnapFile {
            created: now.to_rfc3339(),
            sessions,
        };
        let body = serde_json::to_string_pretty(&file)? + "\n";
        let dir = self.snap_dir();
        std::fs::create_dir_all(&dir)?;
        let name = format!("{}.json", now.format("%Y%m%dT%H%M%SZ"));
        std::fs::write(dir.join(&name), &body)?;
        let tmp = dir.join(format!("latest.json.tmp{}", std::process::id()));
        std::fs::write(&tmp, &body)?;
        std::fs::rename(&tmp, dir.join("latest.json"))?;
        Ok(format!("snapshot of {n} session(s) saved ({name})"))
    }

    /// The latest snapshot.
    pub fn latest_snapshot(&self) -> Result<(PathBuf, SnapFile)> {
        let p = self.snap_dir().join("latest.json");
        let Ok(txt) = std::fs::read_to_string(&p) else {
            bail!("no snapshot saved yet")
        };
        let f: SnapFile =
            serde_json::from_str(&txt).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
        Ok((p, f))
    }

    /// Relaunch every session in `file` that is not running. A tmux session that
    /// already existed is skipped; a second entry for a session this restore created gets a
    /// window in it.
    pub fn snapshot_restore(&self, file: &SnapFile) -> Result<String> {
        let live: std::collections::HashSet<String> =
            (self.live)().into_iter().map(|s| s.session_id).collect();
        let mut created = std::collections::HashSet::new();
        let (mut launched, mut skipped, mut failed) = (0, vec![], vec![]);
        for e in &file.sessions {
            let id = e.session_id.as_deref().unwrap_or("");
            let why = if !valid_id(id) {
                Some("no session id")
            } else if live.contains(id) {
                Some("running")
            } else if !Path::new(&e.worktree).is_dir() {
                Some("worktree gone")
            } else if !created.contains(&e.tmux_session)
                && self.sys.tmux_session_exists(&e.tmux_session)
            {
                Some("tmux session exists")
            } else {
                None
            };
            if let Some(w) = why {
                skipped.push(format!("{} ({w})", e.tmux_session));
                continue;
            }
            let r = Relaunch {
                name: &e.tmux_session,
                worktree: &e.worktree,
                id,
                agent: &e.agent,
                context: &e.context,
            };
            match self.relaunch(&r) {
                Ok(_) => {
                    created.insert(e.tmux_session.clone());
                    launched += 1;
                }
                Err(err) => failed.push(format!("{}: {err}", e.tmux_session)),
            }
        }
        let mut msg = format!(
            "{}restored {launched}",
            if self.dry_run { "dry-run: " } else { "" }
        );
        if !skipped.is_empty() {
            msg += &format!(", skipped {}", skipped.join(", "));
        }
        if !failed.is_empty() {
            msg += &format!(", failed {}", failed.join("; "));
        }
        Ok(msg)
    }
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    type Shared = Arc<Mutex<Vec<Session>>>;

    /// A scratch store and one live session, which the test can take away.
    fn scratch(name: &str) -> (Tmp, Actions, Session, Arc<FakeSystem>, Shared) {
        let d = std::env::temp_dir().join(format!("fermata-act-{name}-{}", std::process::id()));
        let wt = d.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let s = Session {
            session_id: "abc-123".into(),
            agent: "claude-code".into(),
            context: "ctx".into(),
            claude_pid: Some(4242),
            tmux_target: Some("scratch:1.1".into()),
            tmux_session: Some("scratch".into()),
            worktree: wt.to_string_lossy().into_owned(),
            branch: Some("main".into()),
            status: "idle".into(),
            ..Default::default()
        };
        let fake = Arc::new(FakeSystem::default());
        fake.procs.lock().unwrap().insert(4242, "claude".into());
        // claude 4242 runs under the shell of pane %8, which moved from 1.1 to 1.2.
        *fake.panes.lock().unwrap() = crate::panes::tests::table(
            vec![
                crate::panes::tests::pane("%3", 30, "scratch:1.1", "zsh", "/elsewhere"),
                crate::panes::tests::pane("%8", 80, "scratch:1.2", "claude", "/x"),
            ],
            &[(4242, 80), (80, 1), (30, 1)],
        );
        let live: Shared = Arc::new(Mutex::new(vec![s.clone()]));
        let l2 = live.clone();
        let c = Actions {
            store: Store::new(d.join("root")),
            live: Box::new(move || l2.lock().unwrap().clone()),
            relaunch: None,
            sys: fake.clone(),
            dry_run: false,
        };
        (Tmp(d), c, s, fake, live)
    }

    fn calls(f: &FakeSystem) -> Vec<String> {
        f.calls.lock().unwrap().clone()
    }

    #[test]
    fn describe_names_the_session() {
        let (_t, c, s, _f, _) = scratch("desc");
        c.describe(&s, "  new words ").unwrap();
        assert_eq!(c.store.names()["abc-123"], "new words");
    }

    #[test]
    fn close_kills_the_agent_and_its_pane() {
        let (_t, c, s, f, _) = scratch("close");
        let msg = c.close(&s, true).unwrap();
        assert!(msg.contains("killed 4242"), "{msg}");
        assert_eq!(calls(&f), vec!["kill 4242", "kill-pane %8"]);
        assert!(msg.contains("pane scratch:1.2 (moved) closed"), "{msg}");
        // A kiro agent is an agent too.
        let (_t, c, s, f, _) = scratch("closekiro");
        f.procs.lock().unwrap().insert(4242, "kiro-cli".into());
        assert!(c.close(&s, false).unwrap().contains("killed 4242"));
    }

    #[test]
    fn close_refuses_a_pid_that_is_no_agent() {
        let (_t, c, s, f, _) = scratch("pid");
        f.procs.lock().unwrap().insert(4242, "vim".into());
        let msg = c.close(&s, false).unwrap();
        assert!(msg.contains("not an agent"), "{msg}");
        assert!(calls(&f).is_empty());
    }

    #[test]
    fn close_never_kills_a_pane_by_address_alone() {
        let (_t, c, s, f, _) = scratch("nopid");
        // No pane runs claude's process any more; the recorded address now holds a shell.
        *f.panes.lock().unwrap() = crate::panes::tests::table(
            vec![crate::panes::tests::pane(
                "%3",
                30,
                "scratch:1.1",
                "zsh",
                &s.worktree,
            )],
            &[(4242, 1), (30, 1)],
        );
        let msg = c.close(&s, true).unwrap();
        assert!(msg.contains("pane left open"), "{msg}");
        assert_eq!(calls(&f), vec!["kill 4242"]);
        // And when the agent is not running at all, the pane is left alone too.
        let (_t, c, s, f, _) = scratch("dead");
        f.procs.lock().unwrap().clear();
        let msg = c.close(&s, true).unwrap();
        assert!(msg.contains("pane left open"), "{msg}");
        assert!(calls(&f).is_empty());
    }

    #[test]
    fn dry_run_writes_nothing() {
        let (_t, mut c, s, _f, _) = scratch("dry");
        c.dry_run = true;
        c.describe(&s, "x").unwrap();
        c.close(&s, true).unwrap();
        assert!(!c.store.root.exists());
    }

    #[test]
    fn reopen_goes_through_the_agent_seam() {
        let (_t, mut c, mut s, f, _) = scratch("reopen");
        s.closed = true;
        s.agent = "kiro".into();
        // No tmux session: a new detached session.
        let msg = c.reopen(&s).unwrap();
        assert!(
            msg.contains("reopened abc-123") && msg.contains("new session"),
            "{msg}"
        );
        // Session exists: a new window in it.
        f.sessions.lock().unwrap().insert("scratch".into());
        assert!(c.reopen(&s).unwrap().contains("new window"));
        // Gone, with a template configured: the template, quoted.
        f.sessions.lock().unwrap().clear();
        c.relaunch = Some("tmuxinator start code {worktree} {session_id}".into());
        c.reopen(&s).unwrap();
        let k = calls(&f);
        let want = format!(
            "env BATON_SESSION_DIR={} kiro-resume abc-123; exec ",
            s.worktree
        );
        assert!(
            k[0].starts_with("launch scratch ") && k[0].contains(&want),
            "{}",
            k[0]
        );
        assert!(k[1].starts_with("launch scratch "));
        assert_eq!(
            k[2],
            format!("sh tmuxinator start code '{}' 'abc-123'", s.worktree)
        );
        s.worktree = "/nonexistent/fermata".into();
        assert!(c.reopen(&s).is_err());
        s.session_id = "../etc".into();
        assert!(c.reopen(&s).is_err());
    }

    #[test]
    fn quoting() {
        assert_eq!(
            fill_relaunch("x {session} {worktree} {session_id}", "a b", "/it's", "id"),
            r#"x 'a b' '/it'\''s' 'id'"#
        );
        let sh = in_shell("env 'A=b c' claude --resume x");
        assert!(
            sh.contains(r#"-lc 'env '\''A=b c'\'' claude --resume x; exec "#),
            "{sh}"
        );
    }

    #[test]
    fn snapshot_save_then_restore() {
        let (_t, c, _s, f, live) = scratch("snap");
        assert!(c.snapshot_save().unwrap().contains("1 session"));
        let (_, file) = c.latest_snapshot().unwrap();
        assert_eq!(file.sessions.len(), 1);
        assert_eq!(file.sessions[0].session_id.as_deref(), Some("abc-123"));
        assert_eq!(file.sessions[0].agent, "claude-code");
        // Still running: skipped.
        assert!(
            c.snapshot_restore(&c.latest_snapshot().unwrap().1)
                .unwrap()
                .contains("skipped scratch (running)")
        );
        // After a reboot: the session is gone, the tmux session too.
        live.lock().unwrap().clear();
        let msg = c.snapshot_restore(&c.latest_snapshot().unwrap().1).unwrap();
        assert!(msg.contains("restored 1"), "{msg}");
        assert!(calls(&f).iter().any(|c| c.starts_with("launch scratch ")));
        // The tmux session exists already: skipped, nothing launched.
        f.calls.lock().unwrap().clear();
        f.sessions.lock().unwrap().insert("scratch".into());
        assert!(
            c.snapshot_restore(&c.latest_snapshot().unwrap().1)
                .unwrap()
                .contains("tmux session exists")
        );
        assert!(calls(&f).is_empty());
    }

    #[test]
    fn an_old_snapshot_restores_as_claude_code() {
        let (t, c, _s, f, live) = scratch("snapold");
        f.procs.lock().unwrap().clear();
        assert!(c.snapshot_save().unwrap().contains("no live sessions"));
        assert!(c.latest_snapshot().is_err());
        live.lock().unwrap().clear();
        let dir = c.store.root.join("snapshots");
        std::fs::create_dir_all(&dir).unwrap();
        let wt = t.0.join("wt");
        std::fs::write(
            dir.join("latest.json"),
            serde_json::json!({"created": "x", "sessions": [{
                "tmux_session": "old", "worktree": wt, "branch": "b",
                "session_id": "def-456"}]})
            .to_string(),
        )
        .unwrap();
        let msg = c.snapshot_restore(&c.latest_snapshot().unwrap().1).unwrap();
        assert!(msg.contains("restored 1"), "{msg}");
        assert!(calls(&f)[0].contains("claude-code-resume def-456"));
    }
}
