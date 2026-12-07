//! Sessions and background workers, from baton's state directory (`state`).
use crate::model::{Launch, Session, Worker};
use crate::state::{self, WorkerMeta};
use crate::store::Store;
use crate::util::{Stamp, expand_tilde};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Live and closed sessions, with fermata's names and the recaps of idle ones.
pub fn split(
    mut all: Vec<Session>,
    names: &std::collections::BTreeMap<String, String>,
) -> (Vec<Session>, Vec<Session>) {
    for s in all.iter_mut() {
        s.description = names.get(&s.session_id).cloned();
    }
    let (mut closed, mut live): (Vec<Session>, Vec<Session>) =
        all.into_iter().partition(|s| s.closed);
    for s in live.iter_mut().filter(|s| s.is_idle()) {
        s.recap = s.transcript_path.as_deref().and_then(recap);
    }
    live.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
    closed.sort_by(|a, b| {
        b.closed_at
            .as_ref()
            .or(b.last_activity.as_ref())
            .cmp(&a.closed_at.as_ref().or(a.last_activity.as_ref()))
    });
    (live, closed)
}

/// Live sessions, each open question with the decisions that mirror it.
pub fn live_sessions() -> Vec<Session> {
    let st = Store::open();
    let mut live = split(state::all_sessions(), &st.names()).0;
    crate::prompts::attach(&mut live, &crate::prompts::all(&st));
    live
}

pub fn closed_sessions() -> Vec<Session> {
    split(state::all_sessions(), &Store::open().names()).1
}

/// The last recap read from each transcript, and the stamp it was read at.
type Recaps = HashMap<PathBuf, (Stamp, Option<String>)>;
static RECAPS: LazyLock<Mutex<Recaps>> = LazyLock::new(Default::default);

/// A transcript's recap, read again only when the file changed.
fn recap(path: &str) -> Option<String> {
    let p = expand_tilde(path);
    let stamp = Stamp::of(&std::fs::metadata(&p).ok()?);
    let mut cache = RECAPS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, r)) = cache.get(&p).filter(|(s, _)| *s == stamp && s.settled()) {
        return r.clone();
    }
    let r = crate::transcript::recap(&p);
    cache.insert(p, (stamp, r.clone()));
    r
}

/// Whether baton's state directory can be read.
pub fn probe_sessions() -> Result<(), String> {
    state::probe()
}

pub fn same_path(a: &str, b: &str) -> bool {
    !a.is_empty() && a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The task's live session: the one on its leaf in its context, else one whose directory is
/// one of `worktrees`.
pub fn session_for<'a>(
    sessions: &'a [Session],
    context: &str,
    task_id: &str,
    worktrees: &[&str],
) -> Option<&'a Session> {
    sessions
        .iter()
        .find(|s| s.context == context && s.leaf.as_deref() == Some(task_id))
        .or_else(|| {
            sessions
                .iter()
                .find(|s| worktrees.iter().any(|w| same_path(&s.worktree, w)))
        })
}

/// The task's launch record (state.md, "launches/"): a worker's, on its leaf in its context,
/// else launched in one of `worktrees`, the newest when several. None when a live session sits
/// in its pane: that session took the launch over. A home launch is never a task's.
pub fn launch_for<'a>(
    launches: &'a [Launch],
    live: &[Session],
    context: &str,
    task_id: &str,
    worktrees: &[&str],
) -> Option<&'a Launch> {
    let taken = |l: &Launch| {
        l.open_pane().is_some_and(|p| {
            live.iter()
                .any(|s| !s.closed && s.tmux_pane_id.as_deref() == Some(p))
        })
    };
    let worker = |l: &&Launch| l.role != "home" && !taken(l);
    let newest = |a: &&Launch, b: &&Launch| a.launched_at.cmp(&b.launched_at);
    let on_task = launches
        .iter()
        .filter(worker)
        .filter(|l| l.context == context && l.leaf.as_deref() == Some(task_id))
        .max_by(newest);
    on_task.or_else(|| {
        launches
            .iter()
            .filter(worker)
            .filter(|l| worktrees.iter().any(|w| same_path(&l.launch_dir, w)))
            .max_by(newest)
    })
}

/// A Claude Code worker's own transcript: `subagents/agent-<id>.jsonl` beside its session's.
pub fn worker_transcript(session_transcript: &str, worker_id: &str) -> Option<PathBuf> {
    if !crate::store::valid_id(worker_id) {
        return None;
    }
    let p = Path::new(session_transcript)
        .with_extension("")
        .join("subagents")
        .join(format!("agent-{worker_id}.jsonl"));
    p.is_file().then_some(p)
}

/// Every worker in the state directory, with its transcript when its session has one.
pub fn all_workers(sessions: &[Session]) -> Vec<(WorkerMeta, Option<PathBuf>)> {
    let tr: HashMap<&str, &str> = sessions
        .iter()
        .filter_map(|s| Some((s.session_id.as_str(), s.transcript_path.as_deref()?)))
        .collect();
    state::with_index(|i| i.workers())
        .unwrap_or_default()
        .into_iter()
        .map(|w| {
            let t = w
                .session_id
                .as_deref()
                .and_then(|s| tr.get(s))
                .and_then(|t| worker_transcript(t, &w.worker_id));
            (w, t)
        })
        .collect()
}

/// Characters that continue an id: a match must not be followed or preceded by one. A `.` only
/// continues it when more id follows (`ctx-1.2` is not `ctx-1`, but `ctx-1.` ends a sentence).
fn id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// Whether `word` appears in `text` as a whole id, not as part of a longer one.
pub fn contains_id(text: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let mut after = text[i + word.len()..].chars();
        let ok_before = !before.is_some_and(|c| id_char(c) || c == '.');
        let ok_after = match after.next() {
            None => true,
            Some('.') => !after.next().is_some_and(id_char),
            Some(c) => !id_char(c),
        };
        ok_before && ok_after
    })
}

/// The leading run of id characters in an id: what any text naming it has as a whole piece.
fn head(id: &str) -> &str {
    id.split(|c| !id_char(c)).next().unwrap_or("")
}

/// Every worker, findable by task without looking at each one.
#[derive(Default)]
pub struct Workers {
    all: Vec<(WorkerMeta, Option<PathBuf>)>,
    /// Workers by the pieces (runs of id characters) of their description.
    pieces: HashMap<String, Vec<usize>>,
    /// Workers by the task whose log they are in.
    leaves: HashMap<String, Vec<usize>>,
}

impl From<Vec<(WorkerMeta, Option<PathBuf>)>> for Workers {
    fn from(all: Vec<(WorkerMeta, Option<PathBuf>)>) -> Self {
        let mut w = Self::default();
        for (i, (m, _)) in all.iter().enumerate() {
            for p in m.description.split(|c| !id_char(c)) {
                push(&mut w.pieces, p, i);
            }
            if let Some(l) = &m.leaf {
                push(&mut w.leaves, l, i);
            }
        }
        w.all = all;
        w
    }
}

fn push(m: &mut HashMap<String, Vec<usize>>, k: &str, i: usize) {
    match m.get_mut(k) {
        Some(v) => v.push(i),
        None => {
            m.insert(k.to_string(), vec![i]);
        }
    }
}

impl Workers {
    /// Those whose description could name `id`.
    fn naming(&self, id: &str) -> Vec<usize> {
        let h = head(id);
        if h.is_empty() {
            return (0..self.all.len()).collect();
        }
        self.pieces.get(h).cloned().unwrap_or_default()
    }

    /// The task's workers, latest first: named for it or its ticket, or started on it.
    pub fn of(&self, task_id: &str, ticket: Option<&str>) -> Vec<Worker> {
        let mut hits = BTreeSet::new();
        for id in [Some(task_id), ticket].into_iter().flatten() {
            let named = |i: &usize| contains_id(&self.all[*i].0.description, id);
            hits.extend(self.naming(id).into_iter().filter(named));
        }
        hits.extend(self.leaves.get(task_id).into_iter().flatten());
        let mut v: Vec<&(WorkerMeta, Option<PathBuf>)> =
            hits.into_iter().map(|i| &self.all[i]).collect();
        v.sort_by(|a, b| b.0.started.cmp(&a.0.started));
        v.into_iter()
            .map(|(w, t)| Worker {
                description: w.description.clone(),
                transcript: t
                    .as_ref()
                    .map(|t| t.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                finished: w.stopped.is_some(),
                modified: Some(w.stopped.clone().unwrap_or_else(|| w.started.clone())),
                report: w.report.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(description: &str, leaf: Option<&str>) -> (WorkerMeta, Option<PathBuf>) {
        let m = WorkerMeta {
            worker_id: "w".into(),
            description: description.into(),
            session_id: None,
            leaf: leaf.map(str::to_string),
            started: "2026-12-04T10:00:00Z".into(),
            stopped: None,
            report: None,
        };
        (m, None)
    }

    #[test]
    fn matching() {
        let hit = |desc: &str, id: &str, ticket: Option<&str>| {
            let w = Workers::from(vec![worker("another", None), worker(desc, None)]);
            let v = w.of(id, ticket);
            v.iter().any(|w| w.description == desc)
        };
        // `<id>:` is the convention.
        assert!(hit("ctx-01z: review #4602", "ctx-01z", None));
        assert!(!hit("ctx-01zz: x", "ctx-01z", None));
        assert!(hit("ABC-123 dedupe", "ctx-1kj", Some("ABC-123")));
        assert!(!hit("ABC-1234 x", "ctx-1kj", Some("ABC-123")));
        // Anywhere, as a whole word.
        assert!(hit("[XY] ctx-1v.2.8 resume and ship", "ctx-1v.2.8", None));
        assert!(hit("ship (ctx-9)", "ctx-9", None));
        assert!(hit("finish ctx-9.", "ctx-9", None));
        assert!(hit("finish ctx-9. Then rest", "ctx-9", None));
        assert!(!hit("[XY] ctx-1v.2.8 resume", "ctx-1v.2", None));
        assert!(!hit("[XY] ctx-1v.2.8 resume", "ctx-1v", None));
        assert!(!hit("xctx-9 build", "ctx-9", None));
        assert!(!hit("a.ctx-9 build", "ctx-9", None));
        assert!(!hit("ctx-9-slug build", "ctx-9", None));
        assert!(!hit("anything", "", None));
        // Ids that do not start with, or hold more than, id characters.
        assert!(hit("fix #42 now", "#42", None));
        assert!(hit("fix team/7: x", "team/7", None));
        assert!(hit("ctx-9 and ctx-9 and ABC-1", "ctx-9", Some("ABC-1")));
    }

    #[test]
    fn by_leaf() {
        let all = Workers::from(vec![
            worker("no id here", None),
            worker("no id here", Some("ctx-9")),
            worker("ctx-9: x", Some("ctx-9")),
        ]);
        assert_eq!(all.of("ctx-9", None).len(), 2, "listed once");
        assert!(all.of("ctx-1", None).is_empty());
    }

    #[test]
    fn worker_transcripts_sit_beside_the_session() {
        let d = std::env::temp_dir().join(format!("fermata-wt-{}", std::process::id()));
        let sub = d.join("s-1/subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("agent-a1.jsonl"), "").unwrap();
        let t = d.join("s-1.jsonl");
        let t = t.to_str().unwrap();
        assert_eq!(worker_transcript(t, "a1"), Some(sub.join("agent-a1.jsonl")));
        assert_eq!(worker_transcript(t, "a2"), None);
        assert_eq!(worker_transcript(t, "../a1"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn live_and_closed() {
        let s = |id: &str, closed: bool, idle: bool| Session {
            session_id: id.into(),
            closed,
            status: if idle { "idle" } else { "working" }.into(),
            ..Default::default()
        };
        let mut names = std::collections::BTreeMap::new();
        names.insert("b".to_string(), "named".to_string());
        let (live, closed) = split(vec![s("a", false, false), s("b", true, true)], &names);
        assert_eq!(live.len(), 1);
        assert_eq!(closed[0].description.as_deref(), Some("named"));
    }

    #[test]
    fn session_match() {
        let s = vec![
            Session {
                worktree: "/a/b".into(),
                ..Default::default()
            },
            Session {
                session_id: "on-leaf".into(),
                context: "c".into(),
                leaf: Some("c-1".into()),
                worktree: "/elsewhere".into(),
                ..Default::default()
            },
        ];
        assert!(session_for(&s, "c", "c-2", &["/a/b/"]).is_some());
        assert!(session_for(&s, "c", "c-2", &["/a"]).is_none());
        let on = session_for(&s, "c", "c-1", &[]).unwrap();
        assert_eq!(on.session_id, "on-leaf");
        assert!(session_for(&s, "d", "c-1", &[]).is_none());
    }
}
