//! The one reader of baton's state directory (baton `references/state.md`), through the
//! `baton-state` library the writer uses. Session files become fermata's `Session`; event logs
//! are read incrementally into an in-memory index. See "Sessions: the baton state directory" in
//! DESIGN.md. fermata never writes here.
use crate::log;
use crate::model::{Launch, Prompt, Session};
use baton_state::model::Body;
use baton_state::read::{self, Context, Cursor, ReadError};
use baton_state::{Event, Launch as StateLaunch, Session as StateSession};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Prompt and question texts are cut to this many characters, as the old records were.
const TEXT_MAX: usize = 2000;
/// The most lines kept in memory per log; older ones are dropped from the index.
const KEEP_LINES: usize = 20_000;
/// The transcript format fermata can read.
pub const CLAUDE_JSONL: &str = "claude-code-jsonl";

/// `${XDG_STATE_HOME:-~/.local/state}/baton/contexts`, or `$FERMATA_STATE_DIR` for tests by hand.
/// None in unit tests, which never read the real directory.
pub fn root() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os("FERMATA_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(baton_state::paths::contexts_root)
}

/// Reports a bad file once per process, by path and reason.
fn report(path: &Path, e: &ReadError) {
    static SEEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
    let key = format!("{}: {e}", path.display());
    if SEEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key.clone())
    {
        log::warn(format!("state directory: {key}"));
    }
}

/// The last good copy of each snapshot, for a file that stops parsing.
static LAST_GOOD: LazyLock<Mutex<HashMap<PathBuf, StateSession>>> = LazyLock::new(Default::default);

/// Every session file under `root`, in every context.
pub fn state_sessions(root: &Path) -> Vec<StateSession> {
    let mut good = LAST_GOOD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut out = vec![];
    for name in read::contexts(root) {
        for (path, r) in Context::new(root, &name).sessions() {
            match r {
                Ok(s) => {
                    good.insert(path, s.clone());
                    out.push(s);
                }
                Err(e) => {
                    report(&path, &e);
                    out.extend(good.get(&path).cloned());
                }
            }
        }
    }
    out
}

/// The last good copy of each launch record, for a file that stops parsing.
static LAST_GOOD_LAUNCH: LazyLock<Mutex<HashMap<PathBuf, StateLaunch>>> =
    LazyLock::new(Default::default);

/// Every launch record under `root` (`launches/`), in every context, as baton wrote it.
pub fn state_launches(root: &Path) -> Vec<StateLaunch> {
    let mut good = LAST_GOOD_LAUNCH
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut out = vec![];
    for name in read::contexts(root) {
        for (path, r) in Context::new(root, &name).launches() {
            match r {
                Ok(l) => {
                    good.insert(path, l.clone());
                    out.push(l);
                }
                Err(e) => {
                    report(&path, &e);
                    out.extend(good.get(&path).cloned());
                }
            }
        }
    }
    out
}

/// fermata's `Launch` for a launch record. `alive` says whether a pid runs; `panes` are the
/// tmux pane ids that exist, `None` when panes cannot be seen (no pane is then taken as gone).
pub fn convert_launch(
    l: &StateLaunch,
    alive: impl Fn(i64) -> bool,
    panes: Option<&HashSet<String>>,
) -> Launch {
    let pane_id = l.pane_id().map(str::to_string);
    Launch {
        context: l.context.clone(),
        role: l.role.clone(),
        leaf: l.leaf.clone(),
        agent: l.agent.clone(),
        launch_dir: l.launch_dir.clone(),
        tmux_target: l
            .tmux
            .as_ref()
            .map(|t| format!("{}:{}.{}", t.session, t.window, t.pane)),
        pid: l.pid,
        launched_at: l.launched_at.clone(),
        pid_dead: l.pid.is_some_and(|p| !alive(p)),
        pane_gone: match (&pane_id, panes) {
            (Some(id), Some(ps)) => !ps.contains(id),
            _ => false,
        },
        pane_id,
    }
}

/// Every launch record under `root`, converted. `panes` is asked only when a record names one.
pub fn launches_at(
    root: &Path,
    alive: impl Fn(i64) -> bool,
    panes: impl FnOnce() -> Option<HashSet<String>>,
) -> Vec<Launch> {
    let raw = state_launches(root);
    let ids = raw
        .iter()
        .any(|l| l.pane_id().is_some())
        .then(panes)
        .flatten();
    raw.iter()
        .map(|l| convert_launch(l, &alive, ids.as_ref()))
        .collect()
}

/// Every launch record on this machine, its process and pane checked now.
pub fn all_launches() -> Vec<Launch> {
    let Some(root) = root() else {
        return vec![];
    };
    launches_at(&root, baton_state::pid_alive, || {
        let t = crate::panes::real_table(crate::panes::CACHE_TTL).ok()?;
        Some(t.panes.into_iter().map(|p| p.id).collect())
    })
}

/// Where a session's file is; `None` for a context name that is no directory name.
pub fn session_path(root: &Path, context: &str, id: &str) -> Option<PathBuf> {
    baton_state::paths::valid_context(context).then(|| {
        root.join(context)
            .join("sessions")
            .join(format!("{}.json", baton_state::paths::encode(id)))
    })
}

/// One session file, read fresh: routing re-reads before it types.
pub fn read_session(root: &Path, context: &str, id: &str) -> Option<StateSession> {
    read::snapshot(&session_path(root, context, id)?).ok()
}

pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect::<String>() + "…"
}

/// The dialog a session's `waiting` is, as the `prompt_open` routing reads: `None` for a wait
/// that opens no dialog (the agent's own "waiting for input").
pub fn dialog(w: &baton_state::Waiting) -> Option<String> {
    match (w.kind.as_str(), w.tool.as_deref()) {
        ("permission", _) => Some("permission".into()),
        ("question" | "dialog", Some(t)) if !t.is_empty() => Some(t.into()),
        ("dialog", _) => Some("elicitation".into()),
        _ => None,
    }
}

/// The prompt a dialog shows. `questions` are the session's questions asked with it, when it
/// asked several.
fn prompt_of(w: &baton_state::Waiting, open: &str, questions: &[(String, Vec<String>)]) -> Prompt {
    let kind = match open {
        "AskUserQuestion" => "question",
        "ExitPlanMode" => "plan",
        "permission" => "permission",
        "elicitation" => "elicitation",
        _ => "question",
    };
    let (text, options) = match questions {
        [_, _, ..] => {
            let part = |(q, o): &(String, Vec<String>)| {
                q.clone() + &o.iter().map(|o| format!("\n  - {o}")).collect::<String>()
            };
            let all: Vec<String> = questions.iter().map(part).collect();
            (cut(&all.join("\n"), TEXT_MAX), vec![])
        }
        _ if kind == "plan" => (
            cut(&format!("Approve this plan?\n{}", w.text.trim()), TEXT_MAX)
                .trim_end()
                .to_string(),
            vec![],
        ),
        _ => (
            cut(w.text.trim(), TEXT_MAX),
            w.options.clone().unwrap_or_default(),
        ),
    };
    Prompt {
        kind: kind.into(),
        text,
        options,
        at: w.since.clone(),
        decisions: vec![],
        agent: String::new(),
    }
}

/// fermata's `Session` for a session file. `questions` are its `question` events at
/// `waiting.since`; `alive` says whether a pid runs.
pub fn convert(
    s: &StateSession,
    questions: &[(String, Vec<String>)],
    alive: impl Fn(i64) -> bool,
) -> Session {
    let dead = s.dead(alive);
    let ended = s.status == "ended";
    let (prompt_open, prompt) = match &s.waiting {
        Some(w) => match dialog(w) {
            Some(d) => {
                let p = prompt_of(w, &d, questions);
                (Some(d), Some(p))
            }
            None => (None, None),
        },
        None => (None, None),
    };
    let transcript = s
        .transcript
        .as_ref()
        .filter(|t| t["format"] == CLAUDE_JSONL)
        .and_then(|t| t["path"].as_str())
        .map(str::to_string);
    let worktree = if s.launch_dir.is_empty() {
        s.cwd.clone()
    } else {
        s.launch_dir.clone()
    };
    Session {
        session_id: s.session_id.clone(),
        agent: s.agent.clone(),
        context: s.context.clone(),
        role: s.role.clone(),
        leaf: s.leaf.clone(),
        tmux_pane_id: s.tmux.as_ref().map(|t| t.pane_id.clone()),
        claude_pid: s.pid,
        tmux_target: s
            .tmux
            .as_ref()
            .map(|t| format!("{}:{}.{}", t.session, t.window, t.pane)),
        tmux_session: s.tmux.as_ref().map(|t| t.session.clone()),
        worktree,
        branch: s.branch.clone(),
        status: if dead {
            "dead".into()
        } else {
            s.status.clone()
        },
        status_message: s.waiting.as_ref().map(|w| w.text.clone()),
        last_prompt: s.last_prompt.clone(),
        last_tool: s.last_tool.clone(),
        description: None,
        last_activity: Some(s.updated_at.clone()),
        session_start: Some(s.started_at.clone()),
        tool_calls: Some(s.tool_calls),
        transcript_path: transcript,
        closed_at: if dead { None } else { s.ended_at.clone() },
        prompt_open: if ended || dead { None } else { prompt_open },
        prompt: if ended || dead { None } else { prompt },
        last_message: s.last_message.clone(),
        idle_since: s.idle_since.clone(),
        declared_state: s.declared_state.clone(),
        closed: ended || dead,
        recap: None,
    }
}

/// One line of a log, with the byte offset just past it.
#[derive(Debug, Clone)]
pub struct Line {
    pub end: u64,
    pub ev: Event,
}

struct Log {
    cursor: Cursor,
    lines: VecDeque<Line>,
    /// The file's identity when read: a different file at the path is read afresh.
    id: String,
}

/// A file's identity, `dev:ino`: what a read offset is kept against, so it survives a rename
/// (the home log's rotation) and does not carry over to a new file at the same path.
pub fn file_id(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", m.dev(), m.ino())
}

/// A background worker, from its `worker-start` and `worker-stop` lines.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerMeta {
    pub worker_id: String,
    pub description: String,
    /// The session that started it.
    pub session_id: Option<String>,
    /// The task whose log it is in (started from a session on the task).
    pub leaf: Option<String>,
    pub started: String,
    pub stopped: Option<String>,
    pub report: Option<String>,
}

/// Every log under a root, read incrementally.
#[derive(Default)]
pub struct Index {
    pub root: PathBuf,
    logs: HashMap<PathBuf, Log>,
}

impl Index {
    pub fn new(root: PathBuf) -> Self {
        Index {
            root,
            logs: HashMap::new(),
        }
    }

    /// Read every log's new lines. A log that shrank (removed and recreated, or rotated) is read
    /// again from its start. Returns whether anything changed.
    pub fn refresh(&mut self) -> bool {
        let mut seen = HashSet::new();
        let mut changed = false;
        for name in read::contexts(&self.root) {
            for path in Context::new(&self.root, &name).logs() {
                seen.insert(path.clone());
                let Ok(meta) = std::fs::metadata(&path) else {
                    continue;
                };
                let id = file_id(&meta);
                let log = self.logs.entry(path.clone()).or_insert_with(|| Log {
                    cursor: Cursor::new(&path),
                    lines: VecDeque::new(),
                    id: id.clone(),
                });
                // Another file at the path (rotated in, recreated), or this one cut short: read
                // it afresh from its start.
                if log.id != id || meta.len() < log.cursor.offset {
                    *log = Log {
                        cursor: Cursor::new(&path),
                        lines: VecDeque::new(),
                        id,
                    };
                    changed = true;
                }
                let start = log.cursor.offset;
                let got = log.cursor.read_new();
                if got.is_empty() {
                    continue;
                }
                changed = true;
                // Each line's end offset, counted from the bytes `Cursor` has just read.
                let ends = line_ends(&path, start, log.cursor.offset);
                for (r, end) in got.into_iter().zip(ends) {
                    match r {
                        Ok(ev) => log.lines.push_back(Line { end, ev }),
                        Err(e) => report(&path, &e),
                    }
                }
                while log.lines.len() > KEEP_LINES {
                    log.lines.pop_front();
                }
            }
        }
        let before = self.logs.len();
        self.logs.retain(|p, _| seen.contains(p));
        changed || self.logs.len() != before
    }

    /// Every log read: its path, file identity and offset.
    pub fn offsets(&self) -> Vec<(PathBuf, String, u64)> {
        self.logs
            .iter()
            .map(|(p, l)| (p.clone(), l.id.clone(), l.cursor.offset))
            .collect()
    }

    /// The lines of one log past `from`.
    pub fn lines_after(&self, path: &Path, from: u64) -> Vec<&Line> {
        self.logs
            .get(path)
            .map(|l| l.lines.iter().filter(|x| x.end > from).collect())
            .unwrap_or_default()
    }

    fn all(&self) -> impl Iterator<Item = &Event> {
        self.logs
            .values()
            .flat_map(|l| l.lines.iter().map(|x| &x.ev))
    }

    /// One session's events, oldest first.
    pub fn of_session(&self, sid: &str) -> Vec<&Event> {
        let mut v: Vec<&Event> = self
            .all()
            .filter(|e| e.session_id.as_deref() == Some(sid))
            .collect();
        v.sort_by(|a, b| a.at.cmp(&b.at));
        v
    }

    /// The questions a session asked at `at`: one dialog's.
    pub fn questions_at(&self, sid: &str, at: &str) -> Vec<(String, Vec<String>)> {
        self.of_session(sid)
            .into_iter()
            .filter(|e| e.at == at)
            .filter_map(|e| match e.body() {
                Some(Body::Question { text, options, .. }) => Some((text, options)),
                _ => None,
            })
            .collect()
    }

    /// Every worker, latest started first.
    pub fn workers(&self) -> Vec<WorkerMeta> {
        let mut by_id: HashMap<(Option<String>, String), WorkerMeta> = HashMap::new();
        let mut stops = vec![];
        for e in self.all() {
            match e.body() {
                Some(Body::WorkerStart {
                    worker_id,
                    description,
                    ..
                }) => {
                    by_id.insert(
                        (e.session_id.clone(), worker_id.clone()),
                        WorkerMeta {
                            worker_id,
                            description,
                            session_id: e.session_id.clone(),
                            leaf: e.leaf.clone(),
                            started: e.at.clone(),
                            stopped: None,
                            report: None,
                        },
                    );
                }
                Some(Body::WorkerStop { worker_id, report }) => {
                    stops.push((e.session_id.clone(), worker_id, e.at.clone(), report));
                }
                _ => {}
            }
        }
        for (sid, id, at, report) in stops {
            if let Some(w) = by_id.get_mut(&(sid, id)) {
                w.stopped = Some(at);
                w.report = report;
            }
        }
        let mut v: Vec<WorkerMeta> = by_id.into_values().collect();
        v.sort_by(|a, b| b.started.cmp(&a.started));
        v
    }
}

/// The offset just past each complete line of `path` between `from` and `to`.
fn line_ends(path: &Path, from: u64, to: u64) -> Vec<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = Vec::new();
    let ok = std::fs::File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(from))?;
        f.take(to.saturating_sub(from)).read_to_end(&mut buf)
    });
    if ok.is_err() {
        return vec![];
    }
    let mut out = vec![];
    let mut start = 0usize;
    for (i, b) in buf.iter().enumerate() {
        if *b == b'\n' {
            // Blank lines are skipped by the reader, so they take no offset.
            if !buf[start..i].iter().all(u8::is_ascii_whitespace) {
                out.push(from + i as u64 + 1);
            }
            start = i + 1;
        }
    }
    out
}

/// The process-wide index of the real root, refreshed on each use.
static INDEX: LazyLock<Mutex<Option<Index>>> = LazyLock::new(Default::default);

/// Run `f` on the real root's index, after reading what is new. `None` when there is no root.
/// Lock order: this index, then `.state-effects.lock`, then the store's `.lock`; never the index
/// while holding either file lock.
pub fn with_index<T>(f: impl FnOnce(&Index) -> T) -> Option<T> {
    with_index_mut(|idx| {
        idx.refresh();
        f(idx)
    })
}

/// As `with_index`, without the refresh: for a caller that refreshes under a lock of its own.
pub fn with_index_mut<T>(f: impl FnOnce(&mut Index) -> T) -> Option<T> {
    let root = root()?;
    let mut g = INDEX.lock().unwrap_or_else(PoisonError::into_inner);
    if g.as_ref().is_none_or(|i| i.root != root) {
        *g = Some(Index::new(root));
    }
    Some(f(g.as_mut()?))
}

/// Every session under `root`, converted, with each open multi-question dialog filled in.
pub fn sessions_at(root: &Path, idx: Option<&Index>) -> Vec<Session> {
    state_sessions(root)
        .iter()
        .map(|s| {
            let qs = match (&s.waiting, idx) {
                (Some(w), Some(i)) => i.questions_at(&s.session_id, &w.since),
                _ => vec![],
            };
            convert(s, &qs, baton_state::pid_alive)
        })
        .collect()
}

/// Every session on this machine, live and closed.
pub fn all_sessions() -> Vec<Session> {
    let Some(root) = root() else {
        return vec![];
    };
    with_index(|i| sessions_at(&root, Some(i))).unwrap_or_default()
}

/// Whether the directory can be read: missing is fine (nothing written yet).
pub fn probe() -> Result<(), String> {
    let root = root().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    match std::fs::read_dir(&root) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", root.display())),
    }
}

/// A session's events as log text, one line each: the session log viewer's.
pub fn log_text(events: &[&Event]) -> String {
    let mut out = String::new();
    for e in events {
        let what = match e.body() {
            Some(Body::SessionStart { role, resumed, .. }) => {
                let how = if resumed == Some(true) {
                    "resumed"
                } else {
                    "started"
                };
                format!("SESSION_START: {how} ({role})")
            }
            Some(Body::SessionEnd { reason }) => {
                format!("SESSION_END: {}", reason.unwrap_or_default())
            }
            Some(Body::Prompt { text, from }) => {
                let tag = if from == "agent" {
                    "AGENT_MESSAGE"
                } else {
                    "PROMPT"
                };
                format!("{tag}: {}", one_line(&text))
            }
            Some(Body::TurnEnd { message, .. }) => format!("STOP: {}", one_line(&message)),
            Some(Body::Question { text, .. }) => format!("QUESTION: {}", one_line(&text)),
            Some(Body::Answer { text, .. }) => format!("ANSWER: {}", one_line(&text)),
            Some(Body::Permission { text, .. }) => format!("PERMISSION: {}", one_line(&text)),
            Some(Body::WorkerStart { description, .. }) => {
                format!("WORKER_START: {}", one_line(&description))
            }
            Some(Body::WorkerStop { worker_id, .. }) => format!("WORKER_STOP: {worker_id}"),
            Some(Body::Lifecycle { step, detail }) => {
                format!("LIFECYCLE: {step} {}", one_line(&detail))
            }
            Some(Body::Transition { cause, .. }) => format!("TRANSITION: {}", one_line(&cause)),
            None => format!("{}: (unknown kind)", e.kind.to_uppercase()),
        };
        out.push_str(&format!("[{}] {what}\n", e.at));
    }
    out
}

fn one_line(s: &str) -> String {
    cut(&s.split_whitespace().collect::<Vec<_>>().join(" "), 300)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use baton_state::{Store, Tmux, Waiting, parse_time};
    use serde_json::json;

    pub struct Tmp(pub PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn scratch(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!(
            "fermata-state-{tag}-{}-{}",
            std::process::id(),
            prompts_seq()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn prompts_seq() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    /// Write a session file as baton's writer would.
    pub fn put_session(root: &Path, ctx: &str, f: impl FnOnce(&mut StateSession)) {
        let st = Store::new(root, ctx).unwrap();
        let mut s = StateSession::new("x", ctx, "2026-12-04T10:00:00Z");
        f(&mut s);
        let id = s.session_id.clone();
        st.update_session(&id, true, |x| *x = s).unwrap();
    }

    pub fn append(root: &Path, ctx: &str, sid: &str, leaf: Option<&str>, at: &str, body: Body) {
        let st = Store::new(root, ctx).unwrap();
        st.append(&Event::new(body, at, "hook:claude-code", Some(sid), leaf))
            .unwrap();
    }

    #[test]
    fn converts_a_waiting_worker() {
        let mut s = StateSession::new("s-1", "jbh", "2026-12-04T10:00:00Z");
        s.agent = "kiro".into();
        s.role = "worker".into();
        s.leaf = Some("jbh-1".into());
        s.launch_dir = "/wt/a".into();
        s.cwd = "/wt/a/sub".into();
        s.pid = Some(42);
        s.tmux = Some(Tmux {
            session: "a".into(),
            window: "1".into(),
            pane: "2".into(),
            pane_id: "%7".into(),
            extra: Default::default(),
        });
        s.status = "needs_input".into();
        let mut w = Waiting::new("question", "Which?", "2026-12-04T10:01:00Z");
        w.options = Some(vec!["A".into(), "B".into()]);
        w.tool = Some("AskUserQuestion".into());
        s.waiting = Some(w);
        s.transcript = Some(json!({"format": CLAUDE_JSONL, "path": "/t.jsonl"}));
        let c = convert(&s, &[], |_| true);
        assert_eq!(c.worktree, "/wt/a");
        assert_eq!(c.tmux_target.as_deref(), Some("a:1.2"));
        assert_eq!(c.tmux_pane_id.as_deref(), Some("%7"));
        assert_eq!(c.prompt_open.as_deref(), Some("AskUserQuestion"));
        let p = c.prompt.unwrap();
        assert_eq!((p.kind.as_str(), p.text.as_str()), ("question", "Which?"));
        assert_eq!(p.options, vec!["A", "B"]);
        assert_eq!(c.transcript_path.as_deref(), Some("/t.jsonl"));
        assert!(!c.closed && c.status == "needs_input");

        let qs = vec![("One?".into(), vec!["x".into()]), ("Two?".into(), vec![])];
        let c = convert(&s, &qs, |_| true);
        assert_eq!(c.prompt.unwrap().text, "One?\n  - x\nTwo?");

        let dead = convert(&s, &[], |_| false);
        assert!(dead.closed && dead.status == "dead" && dead.prompt_open.is_none());
        s.transcript = Some(json!({"format": "kiro", "path": "/k"}));
        assert!(convert(&s, &[], |_| true).transcript_path.is_none());
    }

    #[test]
    fn dialogs_by_kind() {
        let w = |kind: &str, tool: Option<&str>| {
            let mut w = Waiting::new(kind, "t", "s");
            w.tool = tool.map(str::to_string);
            dialog(&w)
        };
        assert_eq!(w("permission", Some("Bash")).as_deref(), Some("permission"));
        assert_eq!(w("permission", None).as_deref(), Some("permission"));
        assert_eq!(
            w("dialog", Some("ExitPlanMode")).as_deref(),
            Some("ExitPlanMode")
        );
        assert_eq!(w("dialog", None).as_deref(), Some("elicitation"));
        assert_eq!(
            w("question", None),
            None,
            "the idle notification opens none"
        );
    }

    #[test]
    fn index_reads_incrementally_and_finds_workers() {
        let t = scratch("index");
        let (r, ctx) = (&t.0, "jbh");
        let mut idx = Index::new(r.clone());
        assert!(!idx.refresh());
        append(
            r,
            ctx,
            "h",
            None,
            "2026-12-04T10:00:00Z",
            Body::WorkerStart {
                worker_id: "w1".into(),
                description: "jbh-1: build".into(),
                agent_type: None,
            },
        );
        append(
            r,
            ctx,
            "s",
            Some("jbh-2"),
            "2026-12-04T10:00:01Z",
            Body::Question {
                text: "Q1".into(),
                options: vec!["a".into()],
                decision: None,
                tool: Some("AskUserQuestion".into()),
            },
        );
        append(
            r,
            ctx,
            "s",
            Some("jbh-2"),
            "2026-12-04T10:00:01Z",
            Body::Question {
                text: "Q2".into(),
                options: vec![],
                decision: None,
                tool: None,
            },
        );
        assert!(idx.refresh());
        assert_eq!(idx.questions_at("s", "2026-12-04T10:00:01Z").len(), 2);
        let w = idx.workers();
        assert_eq!(w.len(), 1);
        assert!(w[0].stopped.is_none());
        append(
            r,
            ctx,
            "h",
            None,
            "2026-12-04T10:05:00Z",
            Body::WorkerStop {
                worker_id: "w1".into(),
                report: Some("done".into()),
            },
        );
        assert!(idx.refresh());
        let w = idx.workers();
        assert_eq!(w[0].report.as_deref(), Some("done"));
        let home = r.join("jbh/events/_home.jsonl");
        let lines = idx.lines_after(&home, 0);
        assert_eq!(lines.len(), 2);
        assert_eq!(idx.lines_after(&home, lines[0].end).len(), 1);
        let off = idx.offsets();
        let (_, id, end) = off.iter().find(|(p, _, _)| *p == home).unwrap();
        let meta = std::fs::metadata(&home).unwrap();
        assert_eq!((id.as_str(), *end), (file_id(&meta).as_str(), meta.len()));
        let text = log_text(&idx.of_session("h"));
        assert!(text.contains("WORKER_START: jbh-1: build") && text.contains("WORKER_STOP: w1"));
    }

    /// Write a launch record as baton's launch step would.
    pub fn put_launch(root: &Path, ctx: &str, leaf: Option<&str>, pane: &str, pid: i64, at: &str) {
        let st = Store::new(root, ctx).unwrap();
        let mut l = StateLaunch::new(ctx, at);
        l.leaf = leaf.map(str::to_string);
        l.role = if leaf.is_some() { "worker" } else { "home" }.into();
        l.agent = "claude-code".into();
        l.launch_dir = "/wt/b".into();
        l.pid = Some(pid);
        l.tmux = Some(Tmux {
            session: "b".into(),
            window: "1".into(),
            pane: "3".into(),
            pane_id: pane.into(),
            extra: Default::default(),
        });
        st.write_launch(l).unwrap();
    }

    #[test]
    fn launches_are_read_with_their_process_and_pane_checked() {
        let t = scratch("launches");
        put_launch(&t.0, "alpha", Some("a-1"), "%3", 31, "2026-12-04T10:00:00Z");
        put_launch(&t.0, "alpha", Some("a-2"), "%4", 41, "2026-12-04T10:00:00Z");
        put_launch(&t.0, "work", None, "%5", 51, "2026-12-04T10:00:00Z");
        let panes: HashSet<String> = ["%3".into(), "%5".into()].into();
        let asked = std::cell::Cell::new(0);
        let v = launches_at(
            &t.0,
            |p| p != 31,
            || {
                asked.set(asked.get() + 1);
                Some(panes.clone())
            },
        );
        assert_eq!((v.len(), asked.get()), (3, 1), "the pane table read once");
        let by = |leaf: Option<&str>| v.iter().find(|l| l.leaf.as_deref() == leaf).unwrap();
        let (a, b, h) = (by(Some("a-1")), by(Some("a-2")), by(None));
        assert!(a.pid_dead && !a.pane_gone, "pid 31 is gone");
        assert!(!b.pid_dead && b.pane_gone, "pane %4 is gone");
        assert_eq!(b.open_pane(), None, "nothing to open");
        assert_eq!((h.role.as_str(), h.open_pane()), ("home", Some("%5")));
        assert_eq!(a.tmux_target.as_deref(), Some("b:1.3"));
        // Panes that cannot be seen are none gone; a bad file keeps its last good copy.
        let file = t.0.join("alpha/launches/a-2.json");
        assert!(file.is_file());
        std::fs::write(&file, "{").unwrap();
        let v = launches_at(&t.0, |_| true, || None);
        assert_eq!(v.len(), 3);
        assert!(v.iter().all(|l| !l.pane_gone && !l.pid_dead));
    }

    #[test]
    fn a_launch_state_by_age_process_and_pane() {
        use crate::model::LaunchState as S;
        let mut l = convert_launch(
            &{
                let mut x = StateLaunch::new("alpha", "2026-12-04T10:00:00Z");
                x.pid = Some(1);
                x
            },
            |_| true,
            None,
        );
        let at =
            |s: i64| parse_time("2026-12-04T10:00:00Z").unwrap() + chrono::Duration::seconds(s);
        let edge = baton_state::launch::STARTING_SECS;
        assert_eq!(l.state(at(edge - 1)), S::Starting);
        assert_eq!(l.state(at(edge)), S::NotStarted, "turns with time alone");
        l.pane_gone = true;
        assert_eq!(l.state(at(5)), S::Failed, "its pane vanished");
        l.pane_gone = false;
        l.pid_dead = true;
        assert_eq!(l.state(at(5)), S::Failed, "its process is gone");
        assert_eq!(
            [S::Starting, S::NotStarted, S::Failed].map(S::text),
            [
                "starting…",
                "agent didn't start (trust prompt? crash?)",
                "launch failed"
            ]
        );
    }

    #[test]
    fn sessions_at_reads_every_context_and_keeps_a_last_good_copy() {
        let t = scratch("sessions");
        put_session(&t.0, "jbh", |s| s.session_id = "a".into());
        put_session(&t.0, "work", |s| {
            s.session_id = "b".into();
            s.status = "ended".into();
            s.ended_at = Some("2026-12-04T11:00:00Z".into());
        });
        let v = sessions_at(&t.0, None);
        assert_eq!(v.len(), 2);
        let b = v.iter().find(|s| s.session_id == "b").unwrap();
        assert!(b.closed && b.closed_at.is_some());
        std::fs::write(t.0.join("jbh/sessions/a.json"), "{").unwrap();
        let v = sessions_at(&t.0, None);
        assert!(v.iter().any(|s| s.session_id == "a"), "last good copy kept");
        assert!(read_session(&t.0, "work", "b").is_some());
        assert!(read_session(&t.0, "../x", "b").is_none());
    }
}
