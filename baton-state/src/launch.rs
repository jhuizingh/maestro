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

    fn seated(&self) -> bool {
        self.pane_id().is_some() || self.pid.is_some()
    }

    /// The file name: `<leaf>.json` for a worker (one record per task, whatever its seat), and
    /// `_home_<seat>.json` for a home session. `_` never appears in an encoded id.
    fn file_name(&self) -> String {
        if let Some(l) = &self.leaf {
            return format!("{}.json", paths::encode(l));
        }
        let seat = match (self.pane_id(), self.pid) {
            (Some(p), _) => paths::encode(p),
            (None, Some(pid)) => format!("pid{pid}"),
            (None, None) => "noseat".into(),
        };
        format!("_home_{seat}.json")
    }

    /// Fold `self`, an earlier record for the same launch, into `new`: what `new` doesn't know
    /// (seat, pid, agent, `extra` keys) is kept. `launched_at` is kept too, unless `new` sits in
    /// a different seat than the one recorded: that is a relaunch.
    fn fold_into(self, new: &mut Launch) {
        let relaunch = new.seated()
            && self.seated()
            && (match (self.pane_id(), new.pane_id()) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            } || matches!((self.pid, new.pid), (Some(a), Some(b)) if a != b));
        if new.tmux.is_none() {
            new.tmux = self.tmux;
        }
        if new.pid.is_none() {
            new.pid = self.pid;
        }
        if new.agent.is_empty() {
            new.agent = self.agent;
        }
        if new.launch_dir.is_empty() {
            new.launch_dir = self.launch_dir;
        }
        for (k, v) in self.extra {
            new.extra.entry(k).or_insert(v);
        }
        if !relaunch {
            new.launched_at = self.launched_at;
        }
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

    /// Write a launch record: an upsert, so baton:start (before its launcher, no seat) and the
    /// launch step in the pane (seat and pid) can both write it, in either order, any number of
    /// times. A worker's record is the task's own (`<leaf>.json`) and absorbs any earlier record
    /// for that task; see [`Launch::fold_into`] for what is kept. Any other record in the same
    /// seat is removed (a pane holds one launch). Returns its path and the records replaced.
    pub fn write_launch(&self, mut l: Launch) -> io::Result<(PathBuf, Vec<PathBuf>)> {
        let dir = self.launch_dir();
        mkdirs(&dir)?;
        let _lock = lock(&dir, LOCK)?;
        let name = l.file_name();
        let mut earlier: Option<Launch> = None;
        let mut gone = Vec::new();
        for (p, r) in self.launches() {
            let here = p.file_name().is_some_and(|n| *n == *name);
            let Ok(o) = r else { continue };
            let mine = here || (l.leaf.is_some() && o.leaf == l.leaf);
            if mine {
                // The record at this name wins over one under an older name for the same task.
                if here || earlier.is_none() {
                    earlier = Some(o);
                }
            } else if !(l.seated() && o.same_seat(l.pane_id(), l.pid)) {
                continue;
            }
            if !here {
                remove_with_lock(&p, &mut gone)?;
            }
        }
        if let Some(o) = earlier {
            o.fold_into(&mut l);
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
        assert!(p.ends_with("launches/wk-1.json"), "{}", p.display());
        s.write_launch(launch(None, Some("%4"), Some(11))).unwrap();
        s.write_launch(launch(Some("wk-2"), None, Some(12)))
            .unwrap();
        assert_eq!(names(&s), ["_home_%254.json", "wk-1.json", "wk-2.json"]);
        // A new launch in pane %3 replaces the old one there, whatever task it was for.
        let (_, gone) = s
            .write_launch(launch(Some("wk-9"), Some("%3"), Some(13)))
            .unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(names(&s), ["_home_%254.json", "wk-2.json", "wk-9.json"]);
        let l: Launch = read::snapshot(&s.launch_dir().join("wk-9.json")).unwrap();
        assert_eq!(
            (l.status.as_str(), l.schema, l.pid),
            ("launching", 2, Some(13))
        );
    }

    fn read_one(s: &Store, name: &str) -> Launch {
        read::snapshot(&s.launch_dir().join(name)).unwrap()
    }

    #[test]
    fn seatless_then_seated_is_one_record_and_keeps_launched_at() {
        let t = scratch("launch-upsert");
        let (s, clock) = store(&t.0);
        let mut first = launch(Some("wk-1"), None, None);
        first.agent = String::new();
        first.extra.insert("by".into(), "start".into());
        s.write_launch(first.clone()).unwrap();
        let l = read_one(&s, "wk-1.json");
        assert_eq!((l.pane_id(), l.pid), (None, None));
        assert_eq!(l.launched_at, "2026-12-03T18:00:00Z");

        // The same call again changes nothing but updated_at.
        *clock.lock().unwrap() += chrono::Duration::seconds(5);
        s.write_launch(first).unwrap();
        assert_eq!(
            read_one(&s, "wk-1.json").launched_at,
            "2026-12-03T18:00:00Z"
        );

        // The launch step in the pane fills in the seat; the record's age carries on.
        *clock.lock().unwrap() += chrono::Duration::seconds(5);
        let mut seated = launch(Some("wk-1"), Some("%3"), Some(10));
        seated.launched_at = "2026-12-03T18:00:10Z".into();
        let (_, gone) = s.write_launch(seated.clone()).unwrap();
        assert!(gone.is_empty());
        assert_eq!(names(&s), ["wk-1.json"]);
        let l = read_one(&s, "wk-1.json");
        assert_eq!((l.pane_id(), l.pid), (Some("%3"), Some(10)));
        assert_eq!(l.launched_at, "2026-12-03T18:00:00Z");
        assert_eq!(l.agent, "claude-code");
        assert_eq!(l.extra["by"], "start", "what the new call lacks is kept");
        assert_eq!(l.updated_at, "2026-12-03T18:00:10Z");

        // A later seatless call (start run again) keeps the seat it doesn't know.
        s.write_launch(launch(Some("wk-1"), None, None)).unwrap();
        let l = read_one(&s, "wk-1.json");
        assert_eq!((l.pane_id(), l.pid), (Some("%3"), Some(10)));
        assert_eq!(l.launched_at, "2026-12-03T18:00:00Z");

        // Same seat and pid again: idempotent.
        s.write_launch(seated).unwrap();
        assert_eq!(
            read_one(&s, "wk-1.json").launched_at,
            "2026-12-03T18:00:00Z"
        );
    }

    #[test]
    fn seated_then_seatless_is_one_record() {
        let t = scratch("launch-upsert-rev");
        let (s, _) = store(&t.0);
        s.write_launch(launch(Some("wk-1"), Some("%3"), Some(10)))
            .unwrap();
        let mut late = launch(Some("wk-1"), None, None);
        late.launched_at = "2026-12-03T18:00:30Z".into();
        s.write_launch(late).unwrap();
        assert_eq!(names(&s), ["wk-1.json"]);
        let l = read_one(&s, "wk-1.json");
        assert_eq!((l.pane_id(), l.pid), (Some("%3"), Some(10)));
        assert_eq!(l.launched_at, "2026-12-03T18:00:00Z");
    }

    #[test]
    fn a_different_seat_is_a_relaunch() {
        let t = scratch("launch-relaunch");
        let (s, _) = store(&t.0);
        s.write_launch(launch(Some("wk-1"), Some("%3"), Some(10)))
            .unwrap();
        let mut again = launch(Some("wk-1"), Some("%3"), Some(11));
        again.launched_at = "2026-12-03T18:05:00Z".into();
        s.write_launch(again).unwrap();
        let l = read_one(&s, "wk-1.json");
        assert_eq!(
            (l.pid, l.launched_at.as_str()),
            (Some(11), "2026-12-03T18:05:00Z")
        );
        let mut moved = launch(Some("wk-1"), Some("%5"), Some(11));
        moved.launched_at = "2026-12-03T18:06:00Z".into();
        s.write_launch(moved).unwrap();
        let l = read_one(&s, "wk-1.json");
        assert_eq!(
            (l.pane_id(), l.launched_at.as_str()),
            (Some("%5"), "2026-12-03T18:06:00Z")
        );
        assert_eq!(names(&s), ["wk-1.json"]);
    }

    #[test]
    fn a_seatless_record_clears_no_seat_and_absorbs_an_older_name() {
        let t = scratch("launch-seatless");
        let (s, _) = store(&t.0);
        s.write_launch(launch(Some("wk-2"), Some("%3"), Some(10)))
            .unwrap();
        // A record under the older `<leaf>_<seat>.json` name.
        let mut old = launch(Some("wk-1"), Some("%4"), Some(12));
        old.schema = crate::SCHEMA;
        replace(
            &s.launch_dir(),
            "wk-1_%254.json",
            &serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        let (_, gone) = s.write_launch(launch(Some("wk-1"), None, None)).unwrap();
        assert_eq!(gone.len(), 1, "the older name only");
        assert_eq!(names(&s), ["wk-1.json", "wk-2.json"]);
        assert_eq!(read_one(&s, "wk-1.json").pane_id(), Some("%4"));
    }

    #[test]
    fn take_over_of_a_seatless_record_by_leaf_and_dir() {
        let t = scratch("launch-take-seatless");
        let (s, _) = store(&t.0);
        s.write_launch(launch(Some("wk-1"), None, None)).unwrap();
        assert!(
            s.take_launch(Some("%3"), Some(10), Some("wk-1"), "/w/other")
                .unwrap()
                .is_empty(),
            "another launch dir"
        );
        let took = s
            .take_launch(Some("%3"), Some(10), Some("wk-1"), "/w/x")
            .unwrap();
        assert_eq!(took.len(), 1);
        assert!(names(&s).is_empty());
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
