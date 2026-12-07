//! Provisional session records (state.md, "launches/"): what baton's launch step writes in a pane
//! before the agent starts, so a worker that never starts is visible. The agent's session-start
//! hook takes the record over; a reader works out "starting", "didn't start" and "launch failed"
//! from its age and its process.

use crate::Store;
use crate::model::Tmux;
use crate::paths;
use crate::read::{self, ReadError};
use crate::store::{lock, mkdirs, remove_with_lock, replace};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};

/// The directory under a context's, beside `sessions/`. Older readers never list it.
pub const DIR: &str = "launches";
/// The one lock every launch-record write takes, so a take-over and a launch never cross.
const LOCK: &str = "launches";
/// A launch younger than this is still starting; older, the agent didn't start.
pub const STARTING_SECS: i64 = 90;
/// A launch whose process is gone is pruned once it is this old.
const KEEP_HOURS: i64 = 24;

/// One launch, written before the agent's first hook can run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Launch {
    pub schema: u32,
    pub context: String,
    /// `home` or `worker`.
    pub role: String,
    pub leaf: Option<String>,
    /// The `agent.type` launched: `claude-code`, `kiro`.
    pub agent: String,
    pub launch_dir: String,
    pub tmux: Option<Tmux>,
    /// The process the agent runs as: the launch step execs the agent, so the pid carries over.
    pub pid: Option<i64>,
    pub launched_at: String,
    /// Always `launching`: the file is gone once the agent's hook takes it over.
    pub status: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a reader makes of a launch record (state.md, "launches/").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchState {
    /// Younger than [`STARTING_SECS`], its process alive: give it time.
    Starting,
    /// Older, its process alive: waiting at a prompt (folder trust?), or hung.
    NotStarted,
    /// Its process is gone: the agent exited or crashed before its first hook.
    Failed,
}

impl LaunchState {
    pub fn as_str(self) -> &'static str {
        match self {
            LaunchState::Starting => "starting",
            LaunchState::NotStarted => "not-started",
            LaunchState::Failed => "failed",
        }
    }
}

impl Launch {
    pub fn new(context: &str, at: &str) -> Self {
        Launch {
            schema: crate::SCHEMA,
            context: context.into(),
            role: "worker".into(),
            leaf: None,
            agent: String::new(),
            launch_dir: String::new(),
            tmux: None,
            pid: None,
            launched_at: at.into(),
            status: "launching".into(),
            updated_at: at.into(),
            extra: Map::new(),
        }
    }

    pub fn pane_id(&self) -> Option<&str> {
        self.tmux
            .as_ref()
            .map(|t| t.pane_id.as_str())
            .filter(|p| !p.is_empty())
    }

    /// Where it stands at `now`, by its age and whether its `pid` is `alive`. A pane that is
    /// gone is `Failed` too, but only a reader that can see panes knows that.
    pub fn state(
        &self,
        now: chrono::DateTime<chrono::Utc>,
        alive: impl Fn(i64) -> bool,
    ) -> LaunchState {
        if self.pid.is_some_and(|p| !alive(p)) {
            return LaunchState::Failed;
        }
        match crate::parse_time(&self.launched_at) {
            Some(t) if (now - t).num_seconds() < STARTING_SECS => LaunchState::Starting,
            _ => LaunchState::NotStarted,
        }
    }

    /// Whether `other` sits in the same seat: the same pane, else (outside tmux) the same pid.
    fn same_seat(&self, pane: Option<&str>, pid: Option<i64>) -> bool {
        match (self.pane_id(), pane) {
            (Some(a), Some(b)) => a == b,
            _ => pid.is_some() && self.pid == pid,
        }
    }

    /// The file name: `<leaf>_<seat>.json`, `_home_<seat>.json` for a home session. `_` never
    /// appears in an encoded id, so the two parts can't run together.
    fn file_name(&self) -> String {
        let who = match &self.leaf {
            Some(l) => paths::encode(l),
            None => "_home".into(),
        };
        let seat = match (self.pane_id(), self.pid) {
            (Some(p), _) => paths::encode(p),
            (None, Some(pid)) => format!("pid{pid}"),
            (None, None) => "noseat".into(),
        };
        format!("{who}_{seat}.json")
    }
}

impl Store {
    fn launch_dir(&self) -> PathBuf {
        self.dir().join(DIR)
    }

    /// Every launch record of this context, with what it holds.
    pub fn launches(&self) -> Vec<(PathBuf, Result<Launch, ReadError>)> {
        read::snapshots(&self.launch_dir())
    }

    /// Write a launch record, replacing any other in the same seat (a new launch in a pane
    /// replaces the old one, as a session does). Returns its path and the records replaced.
    pub fn write_launch(&self, mut l: Launch) -> io::Result<(PathBuf, Vec<PathBuf>)> {
        let dir = self.launch_dir();
        mkdirs(&dir)?;
        let _lock = lock(&dir, LOCK)?;
        let mut gone = Vec::new();
        let name = l.file_name();
        for (p, r) in self.launches() {
            let same = r.is_ok_and(|o| o.same_seat(l.pane_id(), l.pid));
            if same && p.file_name().is_some_and(|n| *n != *name) {
                remove_with_lock(&p, &mut gone)?;
            }
        }
        let at = self.now();
        l.schema = crate::SCHEMA;
        l.context = self.context().into();
        l.status = "launching".into();
        l.updated_at = at;
        let bytes = serde_json::to_vec_pretty(&l).map_err(io::Error::other)?;
        replace(&dir, &name, &bytes)?;
        Ok((dir.join(name), gone))
    }

    /// The agent's session started: remove the launch records it takes over. Those in its seat
    /// (pane, else pid); when none is, those for the same `leaf` launched in `launch_dir` (an
    /// empty `launch_dir` matches nothing: the seat only). Returns what was removed.
    pub fn take_launch(
        &self,
        pane: Option<&str>,
        pid: Option<i64>,
        leaf: Option<&str>,
        launch_dir: &str,
    ) -> io::Result<Vec<PathBuf>> {
        let dir = self.launch_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let _lock = lock(&dir, LOCK)?;
        let all: Vec<(PathBuf, Launch)> = self
            .launches()
            .into_iter()
            .filter_map(|(p, r)| r.ok().map(|l| (p, l)))
            .collect();
        let pane = pane.filter(|p| !p.is_empty());
        let mut hit: Vec<&PathBuf> = all
            .iter()
            .filter(|(_, l)| (pane.is_some() || pid.is_some()) && l.same_seat(pane, pid))
            .map(|(p, _)| p)
            .collect();
        if hit.is_empty() && !launch_dir.is_empty() {
            hit = all
                .iter()
                .filter(|(_, l)| l.leaf.as_deref() == leaf && same_dir(&l.launch_dir, launch_dir))
                .map(|(p, _)| p)
                .collect();
        }
        let mut gone = Vec::new();
        for p in hit {
            remove_with_lock(p, &mut gone)?;
        }
        Ok(gone)
    }

    /// Delete a task's launch records (with its other files, after its worktree is removed).
    pub(crate) fn remove_launches(&self, leaf: &str, gone: &mut Vec<PathBuf>) -> io::Result<()> {
        for (p, r) in self.launches() {
            if r.is_ok_and(|l| l.leaf.as_deref() == Some(leaf)) {
                remove_with_lock(&p, gone)?;
            }
        }
        Ok(())
    }

    /// Pruning: launch records whose process is gone (or never known) and over a day old.
    pub(crate) fn prune_launches(
        &self,
        alive: &impl Fn(i64) -> bool,
        gone: &mut Vec<PathBuf>,
    ) -> io::Result<()> {
        let now = crate::parse_time(&self.now());
        for (p, r) in self.launches() {
            let stale = match r {
                Ok(l) => {
                    let over = l.pid.is_none_or(|p| !alive(p));
                    let old = match (now, crate::parse_time(&l.launched_at)) {
                        (Some(n), Some(t)) => (n - t).num_hours() >= KEEP_HOURS,
                        _ => true,
                    };
                    over && old
                }
                Err(ReadError::OlderSchema(_)) => true,
                Err(_) => false,
            };
            if stale {
                remove_with_lock(&p, gone)?;
            }
        }
        Ok(())
    }
}

fn same_dir(a: &str, b: &str) -> bool {
    let canon = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| Path::new(p).into());
    !a.is_empty() && (a == b || canon(a) == canon(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::scratch;
    use chrono::{DateTime, Utc};
    use std::sync::{Arc, Mutex};

    fn store(root: &Path) -> (Store, Arc<Mutex<DateTime<Utc>>>) {
        let t = Arc::new(Mutex::new(
            crate::parse_time("2026-12-03T18:00:00Z").unwrap(),
        ));
        let c = t.clone();
        let s = Store::new(root, "work")
            .unwrap()
            .with_clock(move || *c.lock().unwrap());
        (s, t)
    }

    fn launch(leaf: Option<&str>, pane: Option<&str>, pid: Option<i64>) -> Launch {
        let mut l = Launch::new("work", "2026-12-03T18:00:00Z");
        l.leaf = leaf.map(str::to_string);
        l.role = if leaf.is_some() { "worker" } else { "home" }.into();
        l.agent = "claude-code".into();
        l.launch_dir = "/w/x".into();
        l.pid = pid;
        l.tmux = pane.map(|p| Tmux {
            session: "s".into(),
            window: "1".into(),
            pane: "1".into(),
            pane_id: p.into(),
            extra: Map::new(),
        });
        l
    }

    fn names(s: &Store) -> Vec<String> {
        s.launches()
            .into_iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn writes_one_record_per_seat() {
        let t = scratch("launch-seat");
        let (s, _) = store(&t.0);
        let (p, gone) = s
            .write_launch(launch(Some("wk-1"), Some("%3"), Some(10)))
            .unwrap();
        assert!(gone.is_empty());
        assert!(p.ends_with("launches/wk-1_%253.json"), "{}", p.display());
        s.write_launch(launch(None, Some("%4"), Some(11))).unwrap();
        s.write_launch(launch(Some("wk-2"), None, Some(12)))
            .unwrap();
        assert_eq!(
            names(&s),
            ["_home_%254.json", "wk-1_%253.json", "wk-2_pid12.json"]
        );
        // A new launch in pane %3 replaces the old one there, whatever task it was for.
        let (_, gone) = s
            .write_launch(launch(Some("wk-9"), Some("%3"), Some(13)))
            .unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(
            names(&s),
            ["_home_%254.json", "wk-2_pid12.json", "wk-9_%253.json"]
        );
        let l: Launch = read::snapshot(&s.launch_dir().join("wk-9_%253.json")).unwrap();
        assert_eq!(
            (l.status.as_str(), l.schema, l.pid),
            ("launching", 2, Some(13))
        );
    }

    #[test]
    fn take_over_by_pane_then_pid_then_leaf_and_dir() {
        let t = scratch("launch-take");
        let (s, _) = store(&t.0);
        s.write_launch(launch(Some("wk-1"), Some("%3"), Some(10)))
            .unwrap();
        s.write_launch(launch(Some("wk-2"), None, Some(12)))
            .unwrap();
        s.write_launch(launch(Some("wk-3"), Some("%5"), Some(14)))
            .unwrap();
        let took = s
            .take_launch(Some("%3"), Some(99), Some("other"), "/elsewhere")
            .unwrap();
        assert_eq!(took.len(), 1, "pane %3 only");
        let took = s.take_launch(None, Some(12), None, "/elsewhere").unwrap();
        assert_eq!(took.len(), 1, "pid 12 outside tmux");
        assert!(
            s.take_launch(Some("%9"), Some(98), Some("nope"), "/w/x")
                .unwrap()
                .is_empty()
        );
        let took = s
            .take_launch(Some("%9"), Some(98), Some("wk-3"), "/w/x")
            .unwrap();
        assert_eq!(took.len(), 1, "nothing in the seat: leaf and launch dir");
        assert!(names(&s).is_empty());
        assert!(t.0.join("work/launches").read_dir().unwrap().all(|e| {
            let n = e.unwrap().file_name();
            n == ".launches.lock"
        }));
    }

    #[test]
    fn states_by_age_and_process() {
        let l = launch(Some("wk-1"), Some("%3"), Some(10));
        let at = |s: i64| {
            crate::parse_time("2026-12-03T18:00:00Z").unwrap() + chrono::Duration::seconds(s)
        };
        assert_eq!(l.state(at(30), |_| true), LaunchState::Starting);
        assert_eq!(
            l.state(at(STARTING_SECS), |_| true),
            LaunchState::NotStarted
        );
        assert_eq!(l.state(at(30), |_| false), LaunchState::Failed);
        let no_pid = launch(Some("wk-1"), Some("%3"), None);
        assert_eq!(no_pid.state(at(600), |_| false), LaunchState::NotStarted);
    }

    #[test]
    fn pruned_when_gone_and_old_and_removed_with_the_task() {
        let t = scratch("launch-prune");
        let (s, clock) = store(&t.0);
        s.write_launch(launch(Some("wk-1"), Some("%3"), Some(10)))
            .unwrap();
        s.write_launch(launch(Some("wk-2"), Some("%4"), Some(11)))
            .unwrap();
        s.write_launch(launch(Some("wk-3"), Some("%5"), Some(12)))
            .unwrap();
        let alive = |p: i64| p == 11;
        assert!(s.prune(alive).unwrap().is_empty(), "too young");
        *clock.lock().unwrap() += chrono::Duration::hours(KEEP_HOURS);
        let pruned = s.prune(alive).unwrap();
        assert_eq!(pruned.len(), 2, "the dead ones; pid 11 still runs");
        let gone = s.remove_task("wk-2").unwrap();
        assert_eq!(gone.len(), 1);
        assert!(names(&s).is_empty());
    }
}
