//! The writer (state.md, "Writing a snapshot file", "Appending to an event log", "Removal").

use crate::model::{Event, Session, Task};
use crate::paths::{self, HOME_LOG, HOME_LOG_CAP, HOME_LOG_OLD};
use crate::read::{self, ReadError};
use chrono::{DateTime, Utc};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// A write whose only change is to `last_activity`/`updated_at` happens at most this often.
const COALESCE_SECS: i64 = 60;
/// Ended or dead home sessions older than this are pruned.
const HOME_KEEP_DAYS: i64 = 7;

/// What a snapshot write did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The file didn't exist and was created.
    Created,
    /// Something a reader shows changed, and the file was rewritten.
    Changed,
    /// Only the activity stamps moved, more than a minute after the last write.
    Touched,
    /// Nothing changed (or only the stamps, within the minute): the file was left alone.
    Unchanged,
    /// No such file, and the write was not allowed to create one.
    Absent,
    /// The file has a newer schema than this writer's, and was left alone.
    NewerSchema,
}

impl Written {
    /// Whether the file on disk changed.
    pub fn wrote(self) -> bool {
        matches!(self, Written::Created | Written::Changed | Written::Touched)
    }
}

type Clock = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// The writer for one context's directory.
pub struct Store {
    dir: PathBuf,
    context: String,
    clock: Clock,
}

trait Snapshot: Serialize + DeserializeOwned {
    fn updated_at(&self) -> &str;
    fn set_updated_at(&mut self, at: &str);
}

impl Snapshot for Task {
    fn updated_at(&self) -> &str {
        &self.updated_at
    }
    fn set_updated_at(&mut self, at: &str) {
        self.updated_at = at.into();
    }
}

impl Snapshot for Session {
    fn updated_at(&self) -> &str {
        &self.updated_at
    }
    fn set_updated_at(&mut self, at: &str) {
        self.updated_at = at.into();
    }
}

impl Store {
    /// The store for `context` under `contexts_root` (normally [`paths::contexts_root`]).
    /// Nothing is created until the first write.
    pub fn new(contexts_root: &Path, context: &str) -> io::Result<Self> {
        if !paths::valid_context(context) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a context name: {context:?}"),
            ));
        }
        Ok(Store {
            dir: contexts_root.join(context),
            context: context.into(),
            clock: Box::new(Utc::now),
        })
    }

    /// The store for `context` at the default place.
    pub fn open(context: &str) -> io::Result<Self> {
        let root = paths::contexts_root()
            .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
        Self::new(&root, context)
    }

    /// Replace the clock (for tests).
    pub fn with_clock(mut self, clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn context(&self) -> &str {
        &self.context
    }

    /// The current time, as the contract writes it.
    pub fn now(&self) -> String {
        crate::stamp((self.clock)())
    }

    pub fn task_path(&self, leaf: &str) -> PathBuf {
        self.dir
            .join("tasks")
            .join(format!("{}.json", paths::encode(leaf)))
    }

    pub fn session_path(&self, id: &str) -> PathBuf {
        self.dir
            .join("sessions")
            .join(format!("{}.json", paths::encode(id)))
    }

    /// The event log `leaf`'s events go to; `None` is the home sessions' log.
    pub fn log_path(&self, leaf: Option<&str>) -> PathBuf {
        let name = match leaf {
            Some(l) => format!("{}.jsonl", paths::encode(l)),
            None => HOME_LOG.into(),
        };
        self.dir.join("events").join(name)
    }

    /// Change a task's file under its lock. `create` allows creating it; `f` changes only the
    /// fields its caller owns.
    pub fn update_task(
        &self,
        leaf: &str,
        create: bool,
        f: impl FnOnce(&mut Task),
    ) -> io::Result<Written> {
        let at = self.now();
        let fresh = create.then(|| {
            let ctx = self.context.clone();
            let leaf = leaf.to_string();
            let at = at.clone();
            move || Task::new(&leaf, &ctx, &at, "")
        });
        self.update(&self.task_path(leaf), &at, fresh, f)
    }

    /// Change a session's file under its lock, as [`Store::update_task`].
    pub fn update_session(
        &self,
        id: &str,
        create: bool,
        f: impl FnOnce(&mut Session),
    ) -> io::Result<Written> {
        let at = self.now();
        let fresh = create.then(|| {
            let ctx = self.context.clone();
            let id = id.to_string();
            let at = at.clone();
            move || Session::new(&id, &ctx, &at)
        });
        self.update(&self.session_path(id), &at, fresh, f)
    }

    fn update<T: Snapshot>(
        &self,
        path: &Path,
        at: &str,
        fresh: Option<impl FnOnce() -> T>,
        f: impl FnOnce(&mut T),
    ) -> io::Result<Written> {
        let parent = path.parent().expect("a state file has a directory");
        let name = file_name(path);
        if fresh.is_some() {
            mkdirs(parent)?;
        } else if !path.exists() {
            return Ok(Written::Absent);
        }
        let _lock = lock(parent, &name)?;
        let (old, mut doc) = match read::snapshot::<T>(path) {
            Ok(t) => {
                let v = serde_json::to_value(&t).map_err(io::Error::other)?;
                (Some(v), t)
            }
            Err(ReadError::NewerSchema(_)) => return Ok(Written::NewerSchema),
            // A file that doesn't parse is replaced: renames are atomic, so it was never ours.
            Err(ReadError::Missing | ReadError::Bad(_)) => match fresh {
                Some(fresh) => (None, fresh()),
                None => return Ok(Written::Absent),
            },
        };
        f(&mut doc);
        let verdict = match &old {
            None => Written::Created,
            Some(old) => {
                let new = serde_json::to_value(&doc).map_err(io::Error::other)?;
                if shown(old) != shown(&new) {
                    Written::Changed
                } else if old.get("last_activity") != new.get("last_activity")
                    && self.minute_since(old)
                {
                    Written::Touched
                } else {
                    return Ok(Written::Unchanged);
                }
            }
        };
        if verdict != Written::Created || doc.updated_at().is_empty() {
            doc.set_updated_at(at);
        }
        let bytes = serde_json::to_vec_pretty(&doc).map_err(io::Error::other)?;
        replace(parent, &name, &bytes)?;
        Ok(verdict)
    }

    /// Whether the file was last written at least a minute ago (or its time is unreadable).
    fn minute_since(&self, old: &Value) -> bool {
        let last = old["updated_at"].as_str().and_then(crate::parse_time);
        last.is_none_or(|t| ((self.clock)() - t).num_seconds() >= COALESCE_SECS)
    }

    /// Append one event to its log: the task's, or the home sessions' when it has no leaf.
    pub fn append(&self, event: &Event) -> io::Result<()> {
        let path = self.log_path(event.leaf.as_deref());
        let parent = path.parent().expect("a log has a directory");
        mkdirs(parent)?;
        let name = file_name(&path);
        let mut line = serde_json::to_vec(event).map_err(io::Error::other)?;
        line.push(b'\n');
        let _lock = lock(parent, &name)?;
        if event.leaf.is_none() && fs::metadata(&path).is_ok_and(|m| m.len() >= HOME_LOG_CAP) {
            fs::rename(&path, parent.join(HOME_LOG_OLD))?;
        }
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
        // One write per line, so two appenders holding the lock in turn never interleave.
        f.write_all(&line)
    }

    /// Write a task's derived workflow state, and append a `transition` event when its position
    /// (phase, ball, who, flags) changed. The first derivation counts as a transition from null.
    /// Returns the event appended, if any.
    pub fn set_workflow(
        &self,
        leaf: &str,
        workflow: crate::Workflow,
        cause: &str,
        source: &str,
        occurred_at: Option<&str>,
    ) -> io::Result<Option<Event>> {
        let to = workflow.position();
        let mut from = None;
        let w = self.update_task(leaf, false, |t| {
            from = Some(t.workflow.as_ref().map(crate::Workflow::position));
            t.workflow = Some(workflow);
        })?;
        let Some(from) = from.filter(|f| f.as_ref() != Some(&to)) else {
            return Ok(None);
        };
        if w == Written::NewerSchema {
            return Ok(None);
        }
        let ev = Event::new(
            crate::model::Body::Transition {
                from: from.unwrap_or(Value::Null),
                to,
                cause: cause.into(),
                occurred_at: occurred_at.map(str::to_string),
            },
            &self.now(),
            source,
            None,
            Some(leaf),
        );
        self.append(&ev)?;
        Ok(Some(ev))
    }

    /// Every session file of this context, with what it holds.
    pub fn sessions(&self) -> Vec<(PathBuf, Result<Session, ReadError>)> {
        read::snapshots(&self.dir.join("sessions"))
    }

    /// Delete a task's files after its worktree is removed: its sessions, its event log, then the
    /// task file, each with its lock (state.md, "Removal"). Returns what was deleted.
    pub fn remove_task(&self, leaf: &str) -> io::Result<Vec<PathBuf>> {
        let mut gone = Vec::new();
        for (path, s) in self.sessions() {
            if s.is_ok_and(|s| s.leaf.as_deref() == Some(leaf)) {
                remove_with_lock(&path, &mut gone)?;
            }
        }
        remove_with_lock(&self.log_path(Some(leaf)), &mut gone)?;
        remove_with_lock(&self.task_path(leaf), &mut gone)?;
        Ok(gone)
    }

    /// The pruning run at each home session start: home sessions that ended or died more than 7
    /// days ago, and worker sessions whose task file is already gone. Returns what was deleted.
    pub fn prune(&self, alive: impl Fn(i64) -> bool) -> io::Result<Vec<PathBuf>> {
        let now = (self.clock)();
        let mut gone = Vec::new();
        for (path, s) in self.sessions() {
            let Ok(s) = s else { continue };
            let stale = match s.role.as_str() {
                "worker" => s
                    .leaf
                    .as_deref()
                    .is_some_and(|l| !self.task_path(l).exists()),
                _ => {
                    let over = s.status == "ended" || s.dead(&alive);
                    let since = s.ended_at.as_deref().unwrap_or(&s.updated_at);
                    over && crate::parse_time(since)
                        .is_none_or(|t| (now - t).num_days() >= HOME_KEEP_DAYS)
                }
            };
            if stale {
                remove_with_lock(&path, &mut gone)?;
            }
        }
        Ok(gone)
    }
}

/// A snapshot without the coalesced stamps: what decides whether a write is a change.
fn shown(v: &Value) -> Value {
    let mut v = v.clone();
    if let Value::Object(m) = &mut v {
        m.remove("updated_at");
        m.remove("last_activity");
    }
    v
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .expect("a state file has a name")
        .to_string_lossy()
        .into_owned()
}

fn mkdirs(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// The advisory lock beside `name`, held until the returned file is dropped.
fn lock(dir: &Path, name: &str) -> io::Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(format!(".{name}.lock")))?;
    f.lock()?;
    Ok(f)
}

/// Write `bytes` to a temporary dot file and rename it over `name`.
fn replace(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let rand = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let tmp = dir.join(format!(".{name}.tmp.{}.{rand:016x}", std::process::id()));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.write_all(b"\n")?;
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn remove_with_lock(path: &Path, gone: &mut Vec<PathBuf>) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => gone.push(path.to_path_buf()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(dir) = path.parent() {
        let _ = fs::remove_file(dir.join(format!(".{}.lock", file_name(path))));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::Body;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    /// A scratch contexts root, removed on drop.
    pub struct Scratch(pub PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    pub fn scratch(tag: &str) -> Scratch {
        let rand = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        let p = std::env::temp_dir().join(format!("baton-state-{tag}-{rand:x}"));
        fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }

    /// A store whose clock is set by the returned handle.
    fn store(root: &Path) -> (Store, Arc<Mutex<DateTime<Utc>>>) {
        let t = Arc::new(Mutex::new(
            crate::parse_time("2026-12-03T18:00:00Z").unwrap(),
        ));
        let c = t.clone();
        let s = Store::new(root, "jbh")
            .unwrap()
            .with_clock(move || *c.lock().unwrap());
        (s, t)
    }

    fn advance(t: &Mutex<DateTime<Utc>>, secs: i64) {
        *t.lock().unwrap() += chrono::Duration::seconds(secs);
    }

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn rejects_bad_context_names() {
        assert!(Store::new(Path::new("/x"), "../up").is_err());
    }

    #[test]
    fn creates_with_private_modes_and_no_leftovers() {
        let t = scratch("modes");
        let (s, _) = store(&t.0);
        assert_eq!(
            s.update_task("a/b", false, |_| {}).unwrap(),
            Written::Absent
        );
        assert_eq!(
            s.update_task("a/b", true, |t| t.title = "T".into())
                .unwrap(),
            Written::Created
        );
        let p = s.task_path("a/b");
        assert!(p.ends_with("jbh/tasks/a%2Fb.json"));
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        let names: Vec<_> = fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            names
                .iter()
                .all(|n| n == "a%2Fb.json" || n == ".a%2Fb.json.lock"),
            "{names:?}"
        );
        let task: Task = read::snapshot(&p).unwrap();
        assert_eq!((task.leaf.as_str(), task.title.as_str()), ("a/b", "T"));
        assert_eq!(task.created_at, "2026-12-03T18:00:00Z");
    }

    #[test]
    fn rewrites_only_on_change_and_coalesces_activity() {
        let t = scratch("coalesce");
        let (s, clock) = store(&t.0);
        s.update_task("l", true, |_| {}).unwrap();
        let act = |what: &'static str| {
            move |t: &mut Task| {
                t.last_activity.what = what.into();
            }
        };
        advance(&clock, 10);
        assert_eq!(
            s.update_task("l", false, |_| {}).unwrap(),
            Written::Unchanged
        );
        assert_eq!(
            s.update_task("l", false, act("a")).unwrap(),
            Written::Unchanged
        );
        advance(&clock, 60);
        assert_eq!(
            s.update_task("l", false, act("b")).unwrap(),
            Written::Touched
        );
        let task: Task = read::snapshot(&s.task_path("l")).unwrap();
        assert_eq!(
            (task.last_activity.what.as_str(), task.updated_at.as_str()),
            ("b", "2026-12-03T18:01:10Z")
        );
        advance(&clock, 5);
        assert_eq!(
            s.update_task("l", false, |t| t.last_tool = Some("Bash".into()))
                .unwrap(),
            Written::Changed
        );
        let task: Task = read::snapshot(&s.task_path("l")).unwrap();
        assert_eq!(task.updated_at, "2026-12-03T18:01:15Z");
    }

    #[test]
    fn keeps_newer_schema_files_and_fields_it_does_not_know() {
        let t = scratch("schema");
        let (s, _) = store(&t.0);
        s.update_task("l", true, |_| {}).unwrap();
        let p = s.task_path("l");
        let mut v: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        v["added_later"] = Value::from(7);
        fs::write(&p, v.to_string()).unwrap();
        s.update_task("l", false, |t| t.title = "x".into()).unwrap();
        let v: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        assert_eq!(
            (v["added_later"].as_i64(), v["title"].as_str()),
            (Some(7), Some("x"))
        );

        v.as_object().unwrap();
        let mut v2 = v.clone();
        v2["schema"] = Value::from(2);
        fs::write(&p, v2.to_string()).unwrap();
        assert_eq!(
            s.update_task("l", true, |t| t.title = "y".into()).unwrap(),
            Written::NewerSchema
        );
        assert_eq!(fs::read_to_string(&p).unwrap(), v2.to_string());
    }

    #[test]
    fn appends_lines_and_rotates_the_home_log() {
        let t = scratch("append");
        let (s, _) = store(&t.0);
        let ev = |leaf: Option<&str>, n: usize| {
            Event::new(
                Body::Lifecycle {
                    step: "start".into(),
                    detail: "d".repeat(n),
                },
                "2026-12-03T18:00:00Z",
                "skill:start",
                None,
                leaf,
            )
        };
        s.append(&ev(Some("l"), 1)).unwrap();
        s.append(&ev(Some("l"), 2)).unwrap();
        let text = fs::read_to_string(s.log_path(Some("l"))).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.ends_with('\n'));
        assert_eq!(mode(&s.log_path(Some("l"))), 0o600);

        let big = 15_000; // capped at 16 KiB, so ~70 lines pass 1 MiB
        let mut n = 0;
        while !s.dir().join("events").join(HOME_LOG_OLD).exists() {
            s.append(&ev(None, big)).unwrap();
            n += 1;
            assert!(n < 200);
        }
        let old = fs::metadata(s.dir().join("events").join(HOME_LOG_OLD))
            .unwrap()
            .len();
        assert!(old >= HOME_LOG_CAP);
        assert_eq!(
            fs::read_to_string(s.log_path(None))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[test]
    fn concurrent_appends_never_interleave() {
        let t = scratch("race");
        let root = t.0.clone();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let root = root.clone();
                std::thread::spawn(move || {
                    let s = Store::new(&root, "jbh").unwrap();
                    for j in 0..50 {
                        let e = Event::new(
                            Body::Lifecycle {
                                step: "x".into(),
                                detail: format!("{i}-{j}-{}", "z".repeat(3000)),
                            },
                            "t",
                            "s",
                            None,
                            Some("l"),
                        );
                        s.append(&e).unwrap();
                        s.update_task("l", true, |t| t.last_tool = Some(format!("{i}-{j}")))
                            .unwrap();
                    }
                })
            })
            .collect();
        for th in threads {
            th.join().unwrap();
        }
        let s = Store::new(&root, "jbh").unwrap();
        let text = fs::read_to_string(s.log_path(Some("l"))).unwrap();
        assert_eq!(text.lines().count(), 400);
        for l in text.lines() {
            serde_json::from_str::<Event>(l).unwrap();
        }
        read::snapshot::<Task>(&s.task_path("l")).unwrap();
    }

    #[test]
    fn workflow_changes_log_transitions() {
        let t = scratch("transition");
        let (s, _) = store(&t.0);
        let wf = |phase: &str, inputs: i64| crate::Workflow {
            phase: phase.into(),
            ball: "me".into(),
            who: vec![],
            until: None,
            flags: vec![],
            inputs: serde_json::json!({"n": inputs}),
            observed_at: Value::Null,
            derived_at: "2026-12-03T18:00:00Z".into(),
            extra: Default::default(),
        };
        assert!(
            s.set_workflow("l", wf("building", 1), "c", "refresh", None)
                .unwrap()
                .is_none(),
            "no task"
        );
        s.update_task("l", true, |_| {}).unwrap();
        let e = s
            .set_workflow("l", wf("building", 1), "start", "skill:start", None)
            .unwrap()
            .unwrap();
        assert_eq!(e.fields["from"], Value::Null);
        assert_eq!(e.fields["to"]["phase"], "building");
        assert!(
            s.set_workflow("l", wf("building", 2), "refresh", "refresh", None)
                .unwrap()
                .is_none(),
            "inputs alone are no transition"
        );
        let e = s
            .set_workflow(
                "l",
                wf("in-review", 2),
                "pr",
                "skill:pr",
                Some("2026-12-03T17:59:00Z"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                e.fields["from"]["phase"].as_str(),
                e.fields["occurred_at"].as_str()
            ),
            (Some("building"), Some("2026-12-03T17:59:00Z"))
        );
        let log = fs::read_to_string(s.log_path(Some("l"))).unwrap();
        assert_eq!(log.lines().count(), 2);
        let task: Task = read::snapshot(&s.task_path("l")).unwrap();
        assert_eq!(task.workflow.unwrap().inputs["n"], 2);
    }

    #[test]
    fn removes_a_task_and_prunes_sessions() {
        let t = scratch("remove");
        let (s, clock) = store(&t.0);
        s.update_task("l", true, |_| {}).unwrap();
        for (id, role, leaf) in [
            ("w1", "worker", Some("l")),
            ("w2", "worker", Some("gone")),
            ("h1", "home", None),
            ("h2", "home", None),
        ] {
            s.update_session(id, true, |x| {
                x.role = role.into();
                x.leaf = leaf.map(str::to_string);
            })
            .unwrap();
        }
        s.update_session("h1", false, |x| {
            x.status = "ended".into();
            x.ended_at = Some("2026-12-03T18:00:00Z".into());
        })
        .unwrap();
        s.update_session("h2", false, |x| x.pid = Some(424242))
            .unwrap();
        s.append(&Event::new(
            Body::Lifecycle {
                step: "s".into(),
                detail: String::new(),
            },
            "t",
            "s",
            None,
            Some("l"),
        ))
        .unwrap();

        let pruned = s.prune(|_| true).unwrap();
        assert_eq!(
            pruned,
            vec![s.session_path("w2")],
            "only the orphaned worker, so far"
        );
        advance(&clock, 8 * 86400);
        let mut pruned = s.prune(|p| p != 424242).unwrap();
        pruned.sort();
        assert_eq!(pruned, vec![s.session_path("h1"), s.session_path("h2")]);

        let gone = s.remove_task("l").unwrap();
        assert_eq!(
            gone,
            vec![
                s.session_path("w1"),
                s.log_path(Some("l")),
                s.task_path("l")
            ]
        );
        for dir in ["tasks", "sessions", "events"] {
            let left: Vec<_> = fs::read_dir(s.dir().join(dir)).unwrap().collect();
            assert!(left.is_empty(), "{dir}: {left:?}");
        }
    }
}
