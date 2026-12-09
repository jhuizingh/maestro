//! Load and join: baton's state directory (tasks, decisions, branches, change requests, who you
//! are) → rows, with ticket, progress, sessions and workers. Every task fact comes from the
//! state files (baton's references/state.md); fermata never reads the tracker or the forge.
use crate::adapter::{self, TicketCache};
use crate::baton::{self, Frontend, ShellFrontend};
use crate::cache::DiskCache;
use crate::config::{self, Context};
use crate::fetch::{Fetch, Lookup};
use crate::health::{self, Health, Source};
use crate::log;
use crate::model::{
    Activity, Badge, Branch, Checks, Decision, DecisionStatus, JoinedTask, Launch, Observed,
    PrInfo, Reply, Session, Task, TaskState,
};
use crate::notes::task_decisions;
use crate::sessions::{self, Workers};
use baton_state::read::{self as sread, ReadError};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub type FrontendFactory = dyn Fn(&str) -> Arc<dyn Frontend> + Send + Sync;

#[derive(Debug, Clone, Serialize, Default)]
pub struct Snapshot {
    pub contexts: Vec<Context>,
    pub tasks: Vec<JoinedTask>,
    pub sessions: Vec<Session>,
    /// Launch records (baton's `launches/`): agents launched whose session hasn't started.
    pub launches: Vec<Launch>,
    /// Who you are per context (`context.json`'s `whoami`); a context missing here is unknown.
    pub me: HashMap<String, String>,
    pub errors: Vec<String>,
    pub loaded_at: String,
    /// Each source's health as of the end of this load.
    pub health: Vec<health::Row>,
    /// When baton last read each context's task list (`tasks.observed_at`); None: not yet.
    pub observed: BTreeMap<String, Option<String>>,
    /// The tracker's other non-closed tasks per context, counted by baton, not rows.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub backlog: BTreeMap<String, usize>,
}

pub struct Loader {
    pub baton: Option<PathBuf>,
    /// baton's `contexts/` directory; None when there is none to read (tests, unlocated).
    pub state_root: Option<PathBuf>,
    pub tickets: TicketCache,
    pub disk: Option<DiskCache>,
    pub health: Arc<Health>,
    /// Ask tmux for its panes on each load, for health. Off in tests.
    pub probe_tmux: bool,
    /// Ask `frontend.sh version` (once, and again on a forced load). Off in tests.
    pub probe_frontend: bool,
    /// Read baton's registry for the workspaces (and their adapters). Off in tests.
    pub read_registry: bool,
    version: Mutex<Option<Result<baton::Version, String>>>,
    factory: Box<FrontendFactory>,
}

/// What one context's state directory held.
struct ContextState {
    me: Option<String>,
    observed: Option<String>,
    backlog: usize,
    tasks: Vec<baton_state::Task>,
}

/// A task file's tracker record as fermata's task: the `tracker` part, with `leaf` as its id.
/// A task file whose tracker part was never observed shows its leaf, "not read yet".
pub fn task_of(f: &baton_state::Task) -> Task {
    let Some(t) = &f.tracker else {
        return Task {
            id: f.leaf.clone(),
            title: "(not read yet)".into(),
            status: "unknown".into(),
            decisions: decisions_of(f),
            ..Default::default()
        };
    };
    Task {
        id: f.leaf.clone(),
        title: t.title.clone(),
        description: t.description.clone(),
        notes: t.notes.clone(),
        status: t.status.clone(),
        priority: t.priority,
        assignee: t.assignee.clone(),
        labels: t.labels.clone(),
        parent: t.parent.clone(),
        ancestors: t.ancestors.clone(),
        ancestors_truncated: t.ancestors_truncated,
        remote: t.remote.clone(),
        created_at: t.created_at.clone(),
        updated_at: t.updated_at.clone(),
        state: t
            .state
            .clone()
            .and_then(|v| serde_json::from_value::<TaskState>(v).ok()),
        decisions: decisions_of(f),
    }
}

/// The task file's decisions, resolved ones left out; None while the part was never observed.
fn decisions_of(f: &baton_state::Task) -> Option<Vec<Decision>> {
    let d = f.decisions.as_ref()?;
    Some(
        d.items
            .iter()
            .filter(|d| d.status != "resolved")
            .map(decision_of)
            .collect(),
    )
}

/// A numeric recommendation names its option (`2` → `2) no`).
fn decision_of(d: &baton_state::Decision) -> Decision {
    let rec = d
        .recommendation
        .clone()
        .filter(|r| !r.trim().is_empty())
        .map(|r| {
            r.trim()
                .parse::<usize>()
                .ok()
                .and_then(|n| {
                    d.options
                        .get(n.wrapping_sub(1))
                        .map(|o| format!("{n}) {o}"))
                })
                .unwrap_or(r)
        });
    Decision {
        id: Some(d.id.clone()),
        text: d.question.clone(),
        options: d.options.clone(),
        recommendation: rec,
        status: match d.status.as_str() {
            "answered" => DecisionStatus::Answered,
            "resolved" => DecisionStatus::Resolved,
            _ => DecisionStatus::Open,
        },
        asked_at: d.asked_at.clone(),
        answer: d.answer.as_ref().map(|a| a.text.clone()),
        answered_at: d.answered_at.clone(),
        pending_question: d.pending_question.as_ref().map(|q| q.text.clone()),
        replies: d
            .replies
            .iter()
            .map(|r| Reply {
                kind: r.kind.clone(),
                text: r.text.clone(),
                at: r.at.clone(),
                by: r.by.clone(),
            })
            .collect(),
        asked_by: d.asked_by.clone(),
        resolved_at: d.resolved_at.clone(),
        outcome: d.outcome.clone(),
        ..Default::default()
    }
}

/// The task's branches from the registry, oldest first, then its local worktree when no entry
/// names it.
pub fn branches_of(f: &baton_state::Task) -> Vec<Branch> {
    let mut out: Vec<Branch> = f
        .branches
        .iter()
        .flat_map(|b| &b.items)
        .map(|b| Branch {
            repo: b.repo.clone().unwrap_or_default(),
            branch: b.branch.clone(),
            worktree: b.worktree.clone(),
            status: b.status.clone(),
            pr: b.pr.clone(),
            pr_url: b.pr_url.clone(),
            updated: b.updated.clone(),
            keep_task_open: b.keep_task_open.clone(),
            waiting_on: b.waiting_on.clone(),
            until: b.until.clone(),
        })
        .collect();
    if let Some(wt) = f.worktree.as_deref().filter(|w| !w.is_empty())
        && !out.iter().any(|b| sessions::same_path(&b.worktree, wt))
    {
        out.push(Branch {
            repo: f.repo.clone().unwrap_or_default(),
            branch: f.branch.clone().unwrap_or_default(),
            worktree: wt.to_string(),
            status: "open".into(),
            ..Default::default()
        });
    }
    out
}

/// The forge's lowercase enum as fermata's API spells it (`open` → `OPEN`): the v1 contract.
fn upper(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_ascii_uppercase())
}

/// An observed change request as fermata's PR. `checks.runs` holds each check's latest run,
/// oldest first, so the latest URL is the last one that has a URL.
pub fn pr_of(c: &baton_state::ObservedChange) -> PrInfo {
    let mut checks = Checks::default();
    if let Some(ch) = &c.checks {
        for r in &ch.runs {
            match r.state.as_str() {
                "failing" => {
                    checks.fail += 1;
                    if checks.failing_url.is_none() {
                        checks.failing_url = r.url.clone();
                    }
                }
                "pending" => checks.pending += 1,
                _ => checks.pass += 1,
            }
            if r.url.is_some() {
                checks.latest_url = r.url.clone();
            }
        }
        // A writer that kept no runs still names the failing and pending checks.
        if ch.runs.is_empty() {
            checks.fail = ch.failing.len();
            checks.pending = ch.pending.len();
        }
    }
    PrInfo {
        number: c.number.to_string(),
        url: Some(c.url.clone()).filter(|u| !u.is_empty()),
        state: upper(&c.state).unwrap_or_default(),
        is_draft: c.draft,
        review_decision: c
            .review_decision
            .as_deref()
            .and_then(upper)
            .filter(|d| d != "NONE"),
        checks,
    }
}

/// The task's last activity: the task file's `last_activity`, or the tracker's `updated_at` when
/// that is newer. A file the tracker owner made carries `created` with no source: not activity.
fn last_activity_of(f: &baton_state::Task, updated_at: Option<&str>) -> Option<Activity> {
    let a = &f.last_activity;
    let local = (!a.source.is_empty()).then(|| Activity {
        at: a.at.clone(),
        what: a.what.clone(),
        source: a.source.clone(),
    });
    let tracker = updated_at.map(|at| Activity {
        at: at.into(),
        what: "tracker updated".into(),
        source: "tracker".into(),
    });
    let when = |x: &Activity| crate::util::parse_ts(&x.at);
    [local, tracker]
        .into_iter()
        .flatten()
        .filter(|x| when(x).is_some())
        .max_by_key(when)
}

/// The change request a row shows: the newest branch's that has one, with when it was read.
fn change_of(f: &baton_state::Task) -> Option<&baton_state::ObservedChange> {
    f.branches
        .iter()
        .flat_map(|b| b.items.iter().rev())
        .find_map(|b| b.change.as_ref())
}

/// When baton read each part this row shows (each `observed_at`); None: never read.
pub fn observed_of(f: &baton_state::Task) -> Observed {
    Observed {
        tracker: f.tracker.as_ref().map(|t| t.observed_at.clone()),
        decisions: f.decisions.as_ref().map(|d| d.observed_at.clone()),
        branches: f.branches.as_ref().map(|b| b.observed_at.clone()),
        pr: change_of(f).map(|c| c.observed_at.clone()),
        review: f.review.as_ref().map(|r| r.observed_at.clone()),
    }
}

/// A row is every task file baton keeps, except one the tracker shows closed (it stays only
/// for its local work, until cleanup removes it).
fn shown(f: &baton_state::Task) -> bool {
    f.tracker.as_ref().is_none_or(|t| t.status != "closed")
}

/// One task file, read; None when it is gone or cannot be used.
pub fn task_file(root: &Path, context: &str, id: &str) -> Option<baton_state::Task> {
    let p = sread::Context::new(root, context)
        .dir
        .join("tasks")
        .join(format!("{}.json", baton_state::paths::encode(id)));
    sread::snapshot(&p).ok()
}

/// A task's decisions as its state file shows them, resolved ones included; None while there
/// is no file or its decisions were never read.
pub fn decisions_in_state(root: &Path, context: &str, id: &str) -> Option<Vec<Decision>> {
    let f = task_file(root, context, id)?;
    Some(f.decisions?.items.iter().map(decision_of).collect())
}

impl Loader {
    pub fn new() -> Self {
        let baton = baton::locate_baton();
        let b2 = baton.clone();
        let mut l = Self::with_factory(
            baton,
            Box::new(move |ctx: &str| -> Arc<dyn Frontend> {
                let b = b2.clone().unwrap_or_default();
                Arc::new(ShellFrontend::new(&b, ctx))
            }),
        );
        let d = DiskCache::new(DiskCache::default_dir());
        l.tickets.cache.disk = Some(d.clone());
        l.disk = Some(d);
        l.state_root = crate::state::root();
        l.probe_tmux = true;
        l.probe_frontend = true;
        l.read_registry = true;
        l
    }

    pub fn with_factory(baton: Option<PathBuf>, factory: Box<FrontendFactory>) -> Self {
        let health = Arc::new(Health::default());
        let tickets = TicketCache {
            health: Some(health.clone()),
            ..Default::default()
        };
        Self {
            baton,
            state_root: None,
            tickets,
            disk: None,
            health,
            probe_tmux: false,
            probe_frontend: false,
            read_registry: false,
            version: Mutex::new(None),
            factory,
        }
    }

    /// Where a write for `context` goes: baton's frontend command.
    pub fn frontend(&self, context: &str) -> Arc<dyn Frontend> {
        (self.factory)(context)
    }

    /// `frontend.sh version`, asked once (again when `force`): fermata refuses to act through a
    /// baton whose interface number it was not written for.
    pub fn version(&self, force: bool) -> Result<baton::Version, String> {
        let mut v = self.version.lock().unwrap();
        if force || v.is_none() {
            let r = match &self.baton {
                None => Err("baton not found".to_string()),
                Some(b) => baton::checked(b, force).map_err(|e| format!("{e:#}")),
            };
            self.health.record("", Source::Frontend, "version", &r);
            *v = Some(r);
        }
        v.clone().unwrap()
    }

    /// The contexts: every one with a directory in the state directory, and every registered
    /// workspace (for its adapter, `fermata.yaml`). Registered ones come first, in order.
    pub fn contexts(&self, errors: &mut Vec<String>) -> Vec<Context> {
        let mut out: Vec<Context> = vec![];
        let ws = if self.read_registry {
            config::workspaces()
        } else {
            Ok(vec![])
        };
        match ws {
            Ok(ws) => {
                for w in ws {
                    match config::load_context(&w) {
                        Ok(c) => {
                            if let Some(e) = &c.adapter_error {
                                errors.push(e.clone());
                            }
                            if !out.iter().any(|o| o.name == c.name) {
                                out.push(c);
                            }
                        }
                        Err(e) => errors.push(format!("{}: {e}", w.display())),
                    }
                }
            }
            Err(e) => errors.push(format!("registry: {e}")),
        }
        if let Some(root) = &self.state_root {
            for name in sread::contexts(root) {
                if !out.iter().any(|o| o.name == name) {
                    out.push(Context::named(&name));
                }
            }
        }
        for c in &out {
            self.health.expect(&c.name, Source::State);
            if c.adapter
                .as_ref()
                .and_then(|a| a.ticket.as_ref())
                .is_some_and(|t| !t.info.is_empty())
            {
                self.health.expect(&c.name, Source::Tickets);
            }
        }
        out
    }

    /// One context's state files. A file of a newer schema, or one that does not parse, is
    /// reported (health and log) and skipped; an older one is skipped silently.
    fn read_context(&self, c: &Context) -> ContextState {
        let mut st = ContextState {
            me: None,
            observed: None,
            backlog: 0,
            tasks: vec![],
        };
        let Some(root) = &self.state_root else {
            return st;
        };
        let dir = sread::Context::new(root, &c.name);
        let mut bad: Vec<String> = vec![];
        match dir.summary() {
            Ok(s) => {
                st.me = s
                    .whoami
                    .and_then(|w| w.user)
                    .filter(|u| !u.trim().is_empty());
                if let Some(t) = s.tasks {
                    st.backlog = t.counts.backlog as usize;
                    st.observed = Some(t.observed_at);
                }
            }
            Err(ReadError::Missing | ReadError::OlderSchema(_)) => {}
            Err(e) => bad.push(format!("context.json: {e}")),
        }
        for (p, r) in dir.tasks() {
            match r {
                Ok(t) => st.tasks.push(t),
                Err(ReadError::Missing | ReadError::OlderSchema(_)) => {}
                Err(e) => bad.push(format!(
                    "{}: {e}",
                    p.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
        let r = match bad.first() {
            None => Ok(()),
            Some(e) => {
                for b in &bad {
                    log::warn(format!("{}: state file {b}", c.name));
                }
                Err(format!("{} of the files cannot be read; {e}", bad.len()))
            }
        };
        self.health.record(&c.name, Source::State, "tasks", &r);
        if let Some(at) = st.observed.as_deref().and_then(crate::util::parse_ts) {
            self.health.observed(&c.name, Source::State, at);
        }
        st
    }

    /// Full load from the state files. `fetch` decides the ticket adapter's cache (`Never` for
    /// the first paint, which runs no adapter at all).
    pub fn load_with(&self, fetch: Fetch, force: bool) -> Snapshot {
        let mut errors = vec![];
        let contexts = self.contexts(&mut errors);
        if self.probe_frontend
            && let Err(e) = self.version(force)
        {
            errors.push(format!("baton frontend: {e}"));
        }
        let (live, launches, workers) = std::thread::scope(|sc| {
            if self.probe_tmux {
                sc.spawn(|| {
                    let t = crate::panes::real_table(std::time::Duration::from_secs(5));
                    self.health.record("", Source::Tmux, "list-panes", &t);
                });
            }
            let probe = sessions::probe_sessions();
            self.health.record("", Source::Sessions, "sessions", &probe);
            let live = sessions::live_sessions();
            let launches = crate::state::all_launches();
            let workers = Workers::from(sessions::all_workers(&live));
            (live, launches, workers)
        });
        let (mut tasks, mut me, mut observed, mut backlog) =
            (vec![], HashMap::new(), BTreeMap::new(), BTreeMap::new());
        std::thread::scope(|sc| {
            let hs: Vec<_> = contexts
                .iter()
                .map(|c| {
                    let (live, workers) = (&live, &workers);
                    sc.spawn(move || {
                        let st = self.read_context(c);
                        let joined: Vec<JoinedTask> = std::thread::scope(|sc2| {
                            let hs: Vec<_> = st
                                .tasks
                                .iter()
                                .filter(|f| shown(f))
                                .map(|f| sc2.spawn(move || self.join(c, f, live, workers, fetch)))
                                .collect();
                            hs.into_iter().filter_map(|h| h.join().ok()).collect()
                        });
                        (st.me, st.observed, st.backlog, joined)
                    })
                })
                .collect();
            for (c, h) in contexts.iter().zip(hs) {
                let Ok((who, at, n, joined)) = h.join() else {
                    errors.push(format!("{}: loader panicked", c.name));
                    continue;
                };
                if let Some(w) = who {
                    me.insert(c.name.clone(), w);
                }
                if n > 0 {
                    backlog.insert(c.name.clone(), n);
                }
                observed.insert(c.name.clone(), at);
                tasks.extend(joined);
            }
        });
        for t in &mut tasks {
            attach_launch(t, &launches, &live);
        }
        sort_tasks(&mut tasks);
        for e in &errors {
            log::warn(e);
        }
        Snapshot {
            contexts,
            tasks,
            sessions: live,
            launches,
            me,
            errors,
            loaded_at: chrono::Utc::now().to_rfc3339(),
            health: self.health.rows(),
            observed,
            backlog,
        }
    }

    /// Full load, off the async runtime.
    pub async fn load(self: &Arc<Self>, force: bool) -> Snapshot {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.load_blocking(force))
            .await
            .unwrap_or_default()
    }

    /// Full load. `force` bypasses the ticket adapter's cache and asks baton's version again.
    pub fn load_blocking(&self, force: bool) -> Snapshot {
        self.load_with(Fetch::from(force), force)
    }

    /// The first paint: the same files, with no ticket adapter run (cached tickets only).
    pub fn preview_blocking(&self) -> Snapshot {
        Snapshot {
            loaded_at: String::new(),
            ..self.load_with(Fetch::Never, false)
        }
    }

    /// Re-read one task's file and re-join it; `force` bypasses the ticket cache. None when the
    /// file is gone (the task stopped being active) or cannot be read.
    pub fn reload_one(
        &self,
        c: &Context,
        id: &str,
        live: &[Session],
        force: bool,
    ) -> Option<JoinedTask> {
        let f = task_file(self.state_root.as_ref()?, &c.name, id)?;
        let workers = Workers::from(sessions::all_workers(live));
        Some(self.join(c, &f, live, &workers, Fetch::from(force)))
    }

    /// Ask baton to refresh a context (or one task) from the tracker and the forge, in the
    /// background: what it finds arrives as the state files change.
    pub fn ask_refresh(&self, context: &str, task: Option<&str>) -> anyhow::Result<String> {
        let b = self
            .baton
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("baton not found"))?;
        self.version(false).map_err(anyhow::Error::msg)?;
        baton::refresh(b, context, task)
    }

    pub fn join(
        &self,
        c: &Context,
        f: &baton_state::Task,
        live: &[Session],
        workers: &Workers,
        fetch: impl Into<Fetch>,
    ) -> JoinedTask {
        let force = fetch.into();
        let task = task_of(f);
        let branches = branches_of(f);
        let ad = c.adapter.as_ref();
        let tcfg = ad.and_then(|a| a.ticket.as_ref());
        let remote = task.remote.as_ref().map(|r| r.reference.as_str());
        let ticket_key = tcfg.and_then(|t| adapter::ticket_key(t, &task.labels, remote));
        let ticket_url = match (tcfg, &ticket_key) {
            (Some(t), Some(k)) => adapter::ticket_url(t, k),
            _ => None,
        };
        type TicketLookup = Lookup<crate::model::TicketInfo, crate::model::TicketError>;
        let tl: TicketLookup = match (tcfg, &ticket_key) {
            (Some(t), Some(k)) if !t.info.is_empty() => {
                let mut l = self.tickets.get(&c.name, &c.workspace, t, k, force);
                if let Some(info) = l.value.as_mut() {
                    if info.url.is_none() {
                        info.url = ticket_url.clone();
                    }
                    if let Some(ep) = info.epic.as_mut()
                        && ep.url.is_none()
                    {
                        ep.url = adapter::ticket_url(t, &ep.key);
                    }
                    for a in info.ancestors.iter_mut().filter(|a| a.url.is_none()) {
                        a.url = adapter::ticket_url(t, &a.key);
                    }
                }
                l
            }
            _ => Lookup::none(),
        };
        let progress =
            adapter::read_progress(ad.and_then(|a| a.progress.as_ref()), ticket_key.as_deref());
        let decisions = task_decisions(&task);
        let wts: Vec<&str> = branches
            .iter()
            .map(|b| b.worktree.as_str())
            .filter(|w| !w.is_empty())
            .collect();
        let session = sessions::session_for(live, &c.name, &task.id, &wts).cloned();
        let workers = workers.of(&task.id, ticket_key.as_deref());
        let epic_key = tl
            .value
            .as_ref()
            .and_then(|t| t.epic.as_ref())
            .map(|e| e.key.clone());
        let pin_rank = ad.and_then(|a| {
            adapter::pin_rank(&a.priorities, ticket_key.as_deref(), epic_key.as_deref())
        });
        let mut changes: Vec<String> = vec![];
        changes.extend(task.updated_at.clone());
        changes.extend(branches.iter().filter_map(|b| b.updated.clone()));
        changes.push(f.last_activity.at.clone());
        changes.extend(session.as_ref().and_then(|s| s.last_activity.clone()));
        changes.extend(workers.iter().filter_map(|w| w.modified.clone()));
        let last_change = changes
            .into_iter()
            .filter_map(|s| crate::util::parse_ts(&s))
            .max()
            .map(|d| d.to_rfc3339());
        let last_activity = last_activity_of(f, task.updated_at.as_deref());
        let (review_waiting, review_unknown) = match f.review.as_ref() {
            Some(r) if r.pending == "yes" => (Some(r.why.clone().unwrap_or_default()), None),
            Some(r) if r.pending == "unknown" => (None, Some(r.why.clone().unwrap_or_default())),
            _ => (None, None),
        };
        let mut j = JoinedTask {
            context: c.name.clone(),
            task,
            branches,
            ticket_key,
            ticket_url,
            ticket: tl.value,
            ticket_error: tl.error,
            ticket_stale: tl.stale,
            pr: change_of(f).map(pr_of),
            progress,
            decisions,
            session,
            launch: None,
            workers,
            badge: Badge::Unknown,
            pin_rank,
            last_change,
            last_activity,
            review_waiting,
            review_unknown,
            workflow: f.workflow.as_ref().map(|w| crate::model::Workflow {
                phase: w.phase.clone(),
                ball: w.ball.clone(),
                who: w.who.clone(),
                flags: w.flags.clone(),
            }),
            observed: observed_of(f),
        };
        crate::prompts::apply(&mut j);
        j.badge = badge(&j);
        j
    }
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

/// Its agent's launch record, only while it has no live session of its own: a live session
/// always wins over a launch record.
pub fn attach_launch(j: &mut JoinedTask, launches: &[Launch], live: &[Session]) {
    j.launch = match j.session {
        Some(_) => None,
        None => {
            let wts = j.worktrees();
            sessions::launch_for(launches, live, &j.context, &j.task.id, &wts).cloned()
        }
    };
}

pub fn badge(j: &JoinedTask) -> Badge {
    badge_on(j, chrono::Local::now().date_naive())
}

/// A `working` task with no change for this long and nobody on it is stalled.
pub const STALLED_AFTER_H: i64 = 4;

/// The badge as of `today`, which decides whether a parked task is overdue.
pub fn badge_on(j: &JoinedTask, today: chrono::NaiveDate) -> Badge {
    badge_at(j, today, chrono::Utc::now())
}

/// Declared `waiting-on-review` whose PR has merged, closed or been approved.
fn review_state_stale(j: &JoinedTask) -> bool {
    j.pr.as_ref().is_some_and(|p| {
        p.state == "MERGED"
            || p.state == "CLOSED"
            || p.review_decision.as_deref() == Some("APPROVED")
    })
}

/// Declared `working`, but no unfinished worker, no live session and no recent change.
fn stalled(j: &JoinedTask, now: chrono::DateTime<chrono::Utc>) -> bool {
    if j.workers.iter().any(|w| !w.finished) || j.session.is_some() {
        return false;
    }
    let at = j.task.state.as_ref().and_then(|s| s.at.as_deref());
    let newest = [j.last_change.as_deref(), at]
        .into_iter()
        .flatten()
        .filter_map(crate::util::parse_ts)
        .max();
    newest.is_none_or(|t| now - t > chrono::Duration::hours(STALLED_AFTER_H))
}

/// As `badge_on`, with `now` deciding whether a `working` task is stalled.
pub fn badge_at(
    j: &JoinedTask,
    today: chrono::NaiveDate,
    now: chrono::DateTime<chrono::Utc>,
) -> Badge {
    let open_pr = j.pr.as_ref().filter(|p| p.state == "OPEN");
    let declared = j.task.state.as_ref().map(|s| s.state.as_str());
    let held = j.workflow.as_ref().is_some_and(|w| w.held_elsewhere());
    // While somebody else holds the ball, a session idle at its prompt asks nothing: only a
    // dialog open in the pane, or a permission prompt, does.
    let asks = |s: &Session| {
        s.needs_input() && (!held || s.prompt_open.is_some() || s.status == "needs_permission")
    };
    if j.open_decisions().next().is_some()
        || j.session.as_ref().is_some_and(asks)
        || matches!(declared, Some("waiting-on-me" | "waiting-on-action"))
    {
        Badge::NeedsYou
    } else if j.review_waiting.is_some() {
        Badge::ReviewRequested
    } else if j.review_unknown.is_some() {
        Badge::ReviewUnknown
    } else if j.overdue_on(today) {
        Badge::Overdue
    } else if open_pr.is_some_and(|p| p.checks.fail > 0) {
        Badge::CiFailing
    } else if held {
        Badge::Blocked
    } else if declared == Some("waiting-on-review") && review_state_stale(j) {
        Badge::StateStale
    } else if declared == Some("working") && stalled(j, now) {
        Badge::Stalled
    } else if open_pr.is_some_and(|p| {
        !p.is_draft
            && p.review_decision.as_deref() == Some("APPROVED")
            && p.checks.fail == 0
            && p.checks.pending == 0
    }) {
        Badge::ReadyToMerge
    } else if open_pr.is_some_and(|p| p.checks.pending > 0) {
        Badge::WaitingOnCi
    } else if j.workers.iter().any(|w| !w.finished) {
        Badge::WorkerRunning
    } else if j.session.is_some() {
        Badge::Interactive
    } else if let Some(s) = j
        .task
        .state
        .as_ref()
        .filter(|s| s.badge() != Badge::Unknown)
    {
        s.badge()
    } else if j.task.has_label("ready-for-worktree-delete") || j.kept_open() {
        Badge::Parked
    } else {
        Badge::Unknown
    }
}

/// Sort tier: needs-you > review requested > review unknown > overdue > CI failing > state
/// stale > stalled > ready to merge > waiting on CI > working > unknown > the declared waits.
pub fn badge_rank(b: Badge) -> u8 {
    match b {
        Badge::NeedsYou => 0,
        Badge::ReviewRequested => 1,
        Badge::ReviewUnknown => 2,
        Badge::Overdue => 3,
        Badge::CiFailing => 4,
        Badge::ReadyToMerge => 7,
        Badge::WaitingOnCi => 8,
        Badge::StateStale => 5,
        Badge::Stalled => 6,
        Badge::WorkerRunning | Badge::Interactive | Badge::Working => 9,
        Badge::Unknown => 10,
        Badge::InReview => 11,
        Badge::Blocked => 12,
        Badge::WaitingUntil => 13,
        Badge::Paused => 14,
        Badge::DoneCleanup | Badge::Parked => 15,
    }
}

/// A review waiting on you or of unknown state (it may be waiting, so it keeps that place),
/// needs-you in a pinned stream, other needs-you, overdue (pinned or
/// not), rest of the pinned streams, then everything else. Within a group: badge tier, then pin
/// order, then most recent change.
pub fn sort_tasks(v: &mut [JoinedTask]) {
    v.sort_by_key(|j| {
        let group = match (
            j.review_waiting.is_some() || j.review_unknown.is_some(),
            j.needs_you(),
            j.badge == Badge::Overdue,
            j.pin_rank.is_some(),
        ) {
            (true, ..) => 0,
            (false, true, _, true) => 1,
            (false, true, _, false) => 2,
            (false, false, true, _) => 3,
            (false, false, false, true) => 4,
            (false, false, false, false) => 5,
        };
        (
            group,
            badge_rank(j.badge),
            j.pin_rank.unwrap_or(usize::MAX),
            Reverse(j.last_change.clone()),
        )
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{Branch, Checks, Worker};
    use serde_json::{Value, json};

    pub fn jt(id: &str) -> JoinedTask {
        JoinedTask {
            context: "c".into(),
            task: Task {
                id: id.into(),
                ..Default::default()
            },
            branches: vec![],
            ticket_key: None,
            ticket_url: None,
            ticket: None,
            ticket_error: None,
            ticket_stale: None,
            pr: None,
            progress: Default::default(),
            decisions: vec![],
            session: None,
            launch: None,
            workers: vec![],
            badge: Badge::Unknown,
            pin_rank: None,
            last_change: None,
            last_activity: None,
            review_waiting: None,
            review_unknown: None,
            workflow: None,
            observed: Default::default(),
        }
    }

    #[test]
    fn sort_order() {
        let mut a = jt("rest-old");
        a.last_change = Some("2026-01-01T00:00:00+00:00".into());
        let mut b = jt("rest-new");
        b.last_change = Some("2026-02-01T00:00:00+00:00".into());
        let mut c = jt("pinned1");
        c.pin_rank = Some(1);
        let mut d = jt("needs");
        d.badge = Badge::NeedsYou;
        let mut e = jt("needs-pinned1");
        e.badge = Badge::NeedsYou;
        e.pin_rank = Some(1);
        let mut f = jt("needs-pinned0");
        f.badge = Badge::NeedsYou;
        f.pin_rank = Some(0);
        let mut g = jt("overdue");
        g.badge = Badge::Overdue;
        let mut r = jt("review-old");
        r.review_waiting = Some("review requested".into());
        r.badge = Badge::ReviewRequested;
        r.last_change = Some("2026-01-01T00:00:00+00:00".into());
        let mut rn = jt("review-new");
        rn.review_waiting = Some("no review submitted yet".into());
        rn.badge = Badge::ReviewRequested;
        rn.last_change = Some("2026-02-01T00:00:00+00:00".into());
        // A review leaf whose review is submitted is just another task.
        let mut done = jt("review-submitted");
        done.task.labels = vec!["pr-review".into()];
        // A review whose state could not be read keeps its place beside the waiting ones.
        let mut u = jt("review-unknown");
        u.review_unknown = Some("PR unreadable (offline)".into());
        u.badge = Badge::ReviewUnknown;
        u.last_change = Some("2026-03-01T00:00:00+00:00".into());
        let mut v = vec![a, b, c, d, u, e, f, g, r, done, rn];
        sort_tasks(&mut v);
        let ids: Vec<_> = v.iter().map(|j| j.task.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "review-new",
                "review-old",
                "review-unknown",
                "needs-pinned0",
                "needs-pinned1",
                "needs",
                "overdue",
                "pinned1",
                "rest-new",
                "rest-old",
                "review-submitted"
            ]
        );
    }

    #[test]
    fn badges() {
        let mut j = jt("x");
        assert_eq!(badge(&j), Badge::Unknown);
        j.task.labels = vec!["keep-task-open".into()];
        assert_eq!(badge(&j), Badge::Parked);
        j.workers.push(Worker {
            description: "x: y".into(),
            transcript: String::new(),
            finished: false,
            modified: None,
            report: None,
        });
        assert_eq!(badge(&j), Badge::WorkerRunning);
        j.pr = Some(PrInfo {
            state: "OPEN".into(),
            checks: Checks {
                pending: 1,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(badge(&j), Badge::WaitingOnCi);
        j.pr = Some(PrInfo {
            state: "OPEN".into(),
            review_decision: Some("APPROVED".into()),
            checks: Checks {
                pass: 2,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(badge(&j), Badge::ReadyToMerge);
        j.pr.as_mut().unwrap().checks.fail = 1;
        assert_eq!(badge(&j), Badge::CiFailing);
        j.review_waiting = Some("review requested".into());
        assert_eq!(badge(&j), Badge::ReviewRequested);
        j.decisions = vec![Default::default()];
        assert_eq!(badge(&j), Badge::NeedsYou);
        // Needs-you on a waiting review keeps the badge, but the review group still sorts first.
        let mut n = jt("plain-needs");
        n.badge = Badge::NeedsYou;
        j.badge = badge(&j);
        let mut v = vec![n, j];
        sort_tasks(&mut v);
        assert_eq!(v[0].task.id, "x");
    }

    #[test]
    fn overdue_parked_task() {
        let day = |s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let today = day("2026-05-10");
        let parked = |until: Option<&str>| Branch {
            keep_task_open: Some("yes".into()),
            waiting_on: Some("the vendor fix".into()),
            until: until.map(Into::into),
            ..Default::default()
        };
        let mut j = jt("x");
        j.branches = vec![parked(Some("2026-05-20"))];
        assert_eq!(badge_on(&j, today), Badge::Parked);
        assert_eq!(
            j.waiting_text().as_deref(),
            Some("waiting on the vendor fix until 2026-05-20")
        );
        j.branches = vec![parked(Some("2026-05-10"))];
        assert_eq!(
            badge_on(&j, today),
            Badge::Parked,
            "due today is not overdue"
        );
        j.branches = vec![parked(Some("soon"))];
        assert_eq!(
            badge_on(&j, today),
            Badge::Parked,
            "a bad date is never overdue"
        );
        j.branches = vec![parked(None)];
        assert_eq!(
            j.waiting_text().as_deref(),
            Some("waiting on the vendor fix")
        );
        // An older entry's date is superseded by the newest one that recorded anything.
        j.branches = vec![parked(Some("2026-05-01")), parked(Some("2026-06-01"))];
        assert_eq!(badge_on(&j, today), Badge::Parked);
        j.branches.reverse();
        assert_eq!(badge_on(&j, today), Badge::Overdue);
        // Overdue outranks CI and a live session, but not needs-you.
        j.session = Some(Default::default());
        assert_eq!(badge_on(&j, today), Badge::Overdue);
        j.decisions = vec![Default::default()];
        assert_eq!(badge_on(&j, today), Badge::NeedsYou);
        // Not kept open: a past date alone means nothing.
        let mut k = jt("y");
        k.branches = vec![Branch {
            until: Some("2026-05-01".into()),
            ..Default::default()
        }];
        assert_eq!(badge_on(&k, today), Badge::Unknown);
        k.task.labels = vec!["keep-task-open".into()];
        assert_eq!(badge_on(&k, today), Badge::Overdue);
    }

    #[test]
    fn a_review_held_by_its_author_is_blocked_not_needs_you() {
        let today = chrono::NaiveDate::parse_from_str("2026-12-02", "%Y-%m-%d").unwrap();
        let wf = |ball: &str, who: &str, flags: &[&str]| crate::model::Workflow {
            phase: "reviewed".into(),
            ball: ball.into(),
            who: vec![who.into()],
            flags: flags.iter().map(|f| f.to_string()).collect(),
        };
        let mut j = jt("r");
        j.task.labels = vec!["pr-review".into()];
        declared(&mut j, "blocked", None);
        j.task.state.as_mut().unwrap().on = Some("pat: the must-fix".into());
        j.workflow = Some(wf("external", "pat: the must-fix", &[]));
        // A session attached, idle at its prompt after a turn that ended on a question.
        j.session = Some(Session {
            status: "needs_input".into(),
            status_message: Some("Claude is waiting for your input".into()),
            ..Default::default()
        });
        let shown = |j: &mut JoinedTask| {
            j.badge = badge_on(j, today);
            (j.badge, j.badge_text())
        };
        assert_eq!(
            shown(&mut j),
            (Badge::Blocked, "blocked · pat: the must-fix".into())
        );
        j.session.as_mut().unwrap().status = "idle".into();
        assert_eq!(shown(&mut j).0, Badge::Blocked);
        // Nothing declared: waiting on the author, grouped with blocked.
        j.task.state = None;
        j.workflow = Some(wf("author", "pat", &[]));
        assert_eq!(shown(&mut j), (Badge::Blocked, "waiting on pat".into()));
        // A dialog open in the pane, a permission prompt, or a decision still needs you.
        let s = j.session.as_mut().unwrap();
        s.status = "needs_input".into();
        s.prompt_open = Some("AskUserQuestion".into());
        assert_eq!(shown(&mut j).0, Badge::NeedsYou);
        let s = j.session.as_mut().unwrap();
        s.prompt_open = None;
        s.status = "needs_permission".into();
        assert_eq!(shown(&mut j).0, Badge::NeedsYou);
        j.session.as_mut().unwrap().status = "idle".into();
        j.decisions = vec![Default::default()];
        assert_eq!(shown(&mut j).0, Badge::NeedsYou);
        j.decisions.clear();
        // The author pushed: baton's verdict says waiting on you, and the declaration is stale.
        j.workflow = Some(wf("me", "", &["declared-stale"]));
        j.review_waiting = Some("pushed since your review (CHANGES_REQUESTED)".into());
        assert_eq!(shown(&mut j).0, Badge::ReviewRequested);
        // Stale and still external is not held either.
        j.review_waiting = None;
        j.workflow = Some(wf("external", "pat", &["declared-stale"]));
        assert_eq!(shown(&mut j).0, Badge::Interactive);
    }

    fn declared(j: &mut JoinedTask, state: &str, until: Option<&str>) {
        j.task.state = Some(crate::model::TaskState {
            state: state.into(),
            until: until.map(Into::into),
            ..Default::default()
        });
    }

    #[test]
    fn declared_state_badges_and_cross_checks() {
        let day = |s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let today = day("2026-12-02");
        let now = crate::util::parse_ts("2026-12-02T12:00:00Z").unwrap();
        let at = |j: &JoinedTask| badge_at(j, today, now);
        let mut j = jt("x");
        assert_eq!(
            at(&j),
            Badge::Unknown,
            "nothing declared is unknown, never idle"
        );
        // Each declared state shows as itself when no world fact outranks it.
        j.last_change = Some("2026-12-02T11:00:00Z".into());
        for (st, b) in [
            ("waiting-on-me", Badge::NeedsYou),
            ("waiting-on-action", Badge::NeedsYou),
            ("working", Badge::Working),
            ("waiting-on-review", Badge::InReview),
            ("paused", Badge::Paused),
            ("done-pending-cleanup", Badge::DoneCleanup),
            ("no-such-state", Badge::Unknown),
        ] {
            declared(&mut j, st, None);
            assert_eq!(at(&j), b, "{st}");
        }
        // blocked stays visible until its date, then turns overdue the day after.
        declared(&mut j, "blocked", Some("2026-12-02"));
        assert_eq!(at(&j), Badge::Blocked);
        declared(&mut j, "blocked", Some("2026-12-01"));
        assert_eq!(at(&j), Badge::Overdue);
        declared(&mut j, "waiting-until", Some("2026-12-01"));
        assert_eq!(at(&j), Badge::Overdue);
        declared(&mut j, "waiting-until", Some("2026-12-09"));
        assert_eq!(at(&j), Badge::WaitingUntil);
        // working with nobody on it and no change for 4 h is stalled; paused never is.
        j.last_change = Some("2026-12-02T07:00:00Z".into());
        declared(&mut j, "working", None);
        assert_eq!(at(&j), Badge::Stalled);
        j.task.state.as_mut().unwrap().at = Some("2026-12-02T10:00:00Z".into());
        assert_eq!(at(&j), Badge::Working, "a fresh declaration is a change");
        j.task.state.as_mut().unwrap().at = None;
        j.session = Some(Default::default());
        assert_eq!(
            at(&j),
            Badge::Interactive,
            "a live session is somebody on it"
        );
        j.session = None;
        j.last_change = None;
        assert_eq!(at(&j), Badge::Stalled, "no readable change time");
        declared(&mut j, "paused", None);
        assert_eq!(at(&j), Badge::Paused);
        // waiting-on-review whose PR merged or was approved is stale; CI failing outranks it.
        declared(&mut j, "waiting-on-review", None);
        j.pr = Some(PrInfo {
            state: "MERGED".into(),
            ..Default::default()
        });
        assert_eq!(at(&j), Badge::StateStale);
        j.pr = Some(PrInfo {
            state: "OPEN".into(),
            checks: Checks {
                fail: 1,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(at(&j), Badge::CiFailing);
        j.pr.as_mut().unwrap().checks.fail = 0;
        assert_eq!(at(&j), Badge::InReview);
        j.pr.as_mut().unwrap().review_decision = Some("APPROVED".into());
        assert_eq!(at(&j), Badge::StateStale);
    }

    #[test]
    fn a_launch_joins_its_task_until_a_live_session_takes_over() {
        let l = |leaf: Option<&str>, dir: &str, at: &str, pane: &str| Launch {
            context: "c".into(),
            role: if leaf.is_some() { "worker" } else { "home" }.into(),
            leaf: leaf.map(Into::into),
            launch_dir: dir.into(),
            pane_id: Some(pane.into()),
            launched_at: at.into(),
            ..Default::default()
        };
        let launches = vec![
            l(Some("x"), "/wt/x", "2026-12-04T10:00:00Z", "%1"),
            l(Some("x"), "/wt/x", "2026-12-04T10:05:00Z", "%2"),
            l(Some("y"), "/wt/y", "2026-12-04T10:00:00Z", "%3"),
            l(None, "/wt/z", "2026-12-04T10:00:00Z", "%4"),
        ];
        let mut j = jt("x");
        attach_launch(&mut j, &launches, &[]);
        assert_eq!(
            j.launch.as_ref().unwrap().pane_id.as_deref(),
            Some("%2"),
            "the newest"
        );
        // By worktree when no record names the task; a home launch never joins one.
        let mut z = jt("z");
        z.branches = vec![Branch {
            worktree: "/wt/z".into(),
            ..Default::default()
        }];
        attach_launch(&mut z, &launches, &[]);
        assert!(z.launch.is_none(), "home launch");
        let mut w = jt("w");
        w.branches = vec![Branch {
            worktree: "/wt/y".into(),
            ..Default::default()
        }];
        attach_launch(&mut w, &launches, &[]);
        assert_eq!(w.launch.as_ref().unwrap().leaf.as_deref(), Some("y"));
        // A live session in the newest's pane took it over: the older record remains.
        let took = Session {
            tmux_pane_id: Some("%2".into()),
            ..Default::default()
        };
        attach_launch(&mut j, &launches, std::slice::from_ref(&took));
        assert_eq!(j.launch.as_ref().unwrap().pane_id.as_deref(), Some("%1"));
        // The task's own live session always wins.
        j.session = Some(took);
        attach_launch(&mut j, &launches, &[]);
        assert!(j.launch.is_none());
    }

    /// In-memory frontend: records writes instead of sending them anywhere.
    #[derive(Default)]
    pub struct FakeFrontend {
        pub notes: Mutex<Vec<(String, String)>>,
        pub replies: Mutex<Vec<[String; 4]>>,
    }

    impl Frontend for FakeFrontend {
        fn note(&self, id: &str, text: &str) -> anyhow::Result<()> {
            self.notes.lock().unwrap().push((id.into(), text.into()));
            Ok(())
        }
        fn reply(&self, id: &str, did: &str, kind: &str, text: &str) -> anyhow::Result<()> {
            let r = [id, did, kind, text].map(String::from);
            self.replies.lock().unwrap().push(r);
            Ok(())
        }
        fn decide(&self, _: &str, _: &baton::NewDecision) -> anyhow::Result<()> {
            Ok(())
        }
        fn resolve(&self, _: &str, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn last_activity_is_the_newer_of_local_work_and_the_tracker() {
        let mut f: baton_state::Task = serde_json::from_value(full_task("wk-1")).unwrap();
        // Local work (20:16) is newer than the tracker's updated_at (20:10).
        let a = last_activity_of(&f, Some("2026-12-03T20:10:00Z")).unwrap();
        assert_eq!(
            (a.what.as_str(), a.source.as_str()),
            ("tool: Bash", "hook:claude-code")
        );
        // A tracker change made later, elsewhere, is the newer activity.
        let a = last_activity_of(&f, Some("2026-12-03T21:00:00Z")).unwrap();
        assert_eq!(
            (a.at.as_str(), a.what.as_str()),
            ("2026-12-03T21:00:00Z", "tracker updated")
        );
        // A file the tracker owner made says `created` with no source: that is not activity.
        f.last_activity.what = "created".into();
        f.last_activity.source = String::new();
        f.last_activity.at = "2026-12-09T00:00:00Z".into();
        let a = last_activity_of(&f, Some("2026-12-03T20:10:00Z")).unwrap();
        assert_eq!(a.source, "tracker");
        assert_eq!(last_activity_of(&f, None), None, "nothing known");
    }

    /// A scratch state directory with a loader reading it, and no baton (so no frontend).
    fn state_rig(tag: &str) -> (crate::state::tests::Tmp, Loader) {
        let t = crate::state::tests::scratch(tag);
        let mut l = Loader::with_factory(None, Box::new(|_| Arc::new(FakeFrontend::default())));
        l.state_root = Some(t.0.clone());
        (t, l)
    }

    const AT: &str = "2026-12-03T20:15:40Z";

    /// A task file as baton writes one, every part observed (state.md's example).
    fn full_task(leaf: &str) -> Value {
        let tracker = json!({
            "title": "Export the report as CSV", "description": "d", "acceptance_criteria": "a",
            "notes": "n", "status": "in_progress", "priority": 2, "type": "task",
            "assignee": "Sam Lee", "parent": "wk-12", "labels": ["needs-decision", "pr-review"],
            "external_ref": null,
            "ancestors": [{"id": "wk-12", "title": "Exports", "type": "epic", "status": "open",
                           "external_ref": "jira-ABC-100"}],
            "ancestors_truncated": true,
            "remote": {"ref": "jira-ABC-100", "from": "wk-12"},
            "state": {"state": "waiting-on-me", "on": null, "until": null, "why": "Which?",
                      "next": null, "by": "Sam Lee", "at": "2026-12-03T20:10:00Z"},
            "created_at": "2026-12-01T09:00:00Z", "updated_at": "2026-12-03T20:10:00Z",
            "closed_at": null, "close_reason": null, "observed_at": "2026-12-03T20:15:41Z"
        });
        let open = json!({
            "id": "d4f2a91", "question": "Which delimiter?", "options": ["comma", "semicolon"],
            "recommendation": "2", "asked_at": "2026-12-03T20:10:00Z", "asked_by": "session",
            "status": "open", "answer": null, "answered_at": null,
            "pending_question": {"text": "why?", "at": AT, "by": "user"},
            "replies": [{"kind": "question", "text": "why?", "at": AT, "by": "user", "via": "fermata"}],
            "resolved_at": null, "resolved_by": null, "outcome": null, "updated_at": AT
        });
        let resolved = json!({
            "id": "d0000001", "question": "Old?", "options": [], "recommendation": null,
            "asked_at": AT, "asked_by": "session", "status": "resolved", "answer": null,
            "answered_at": null, "pending_question": null, "replies": [],
            "resolved_at": AT, "resolved_by": "session", "outcome": "moved on", "updated_at": AT
        });
        let runs = json!([
            {"name": "build", "state": "passing", "url": "https://ci.example/1"},
            {"name": "test", "state": "failing", "url": "https://ci.example/2"},
            {"name": "lint", "state": "pending", "url": null}
        ]);
        let change = json!({
            "forge": "github", "repo": "acme/widgets", "number": 91,
            "url": "https://forge.example/acme/widgets/pull/91",
            "state": "open", "draft": false, "merged_at": null, "mergeable": "yes",
            "checks": {"state": "failing", "failing": ["test"], "pending": ["lint"], "runs": runs},
            "review_decision": "approved", "review_requests": ["pat"],
            "observed_at": "2026-12-03T20:15:43Z"
        });
        let branch = json!({
            "repo": "widgets", "branch": format!("{leaf}-csv"), "worktree": format!("/wt/{leaf}"),
            "status": "pr-open", "pr": "91", "pr_url": "https://forge.example/acme/widgets/pull/91",
            "created": "2026-12-01T09:05:00Z", "updated": "2026-12-03T19:00:00Z",
            "keep_task_open": "yes", "waiting_on": "the release", "until": "2026-12-10",
            "change": change
        });
        let activity = json!({"at": "2026-12-03T20:16:02Z", "what": "tool: Bash", "source": "hook:claude-code"});
        json!({
            "schema": 2, "leaf": leaf, "context": "work", "kind": "task", "agent": "claude-code",
            "repo": "widgets", "branch": format!("{leaf}-csv"), "worktree": format!("/wt/{leaf}"),
            "tracker": tracker,
            "decisions": {"items": [open, resolved], "observed_at": "2026-12-03T20:15:42Z"},
            "branches": {"items": [branch], "observed_at": "2026-12-03T20:15:44Z"},
            "review": {"pending": "yes", "why": "review requested", "observed_at": "2026-12-03T20:15:45Z"},
            "last_prompt": "go", "last_message": "done", "last_tool": "Bash",
            "last_activity": activity,
            "workflow": null, "created_at": "2026-12-01T09:05:00Z", "updated_at": "2026-12-03T20:16:02Z"
        })
    }

    fn put_task(root: &std::path::Path, v: Value) {
        let st = baton_state::Store::new(root, "work").unwrap();
        let t: baton_state::Task = serde_json::from_value(v).unwrap();
        let leaf = t.leaf.clone();
        st.update_task(&leaf, true, |x| *x = t).unwrap();
    }

    fn put_summary(root: &std::path::Path) {
        let st = baton_state::Store::new(root, "work").unwrap();
        st.update_summary(|s| {
            *s = serde_json::from_value(json!({
                "schema": 2, "context": "work",
                "whoami": {"user": "Sam Lee", "source": "git user.name", "observed_at": AT},
                "tasks": {"active": ["wk-1"], "counts": {"active": 1, "backlog": 11, "hidden": 0,
                          "state_unknown": 0}, "observed_at": AT},
                "updated_at": AT
            }))
            .unwrap()
        })
        .unwrap();
    }

    #[test]
    fn rows_come_from_the_state_files_alone() {
        let (t, l) = state_rig("rows");
        put_summary(&t.0);
        put_task(&t.0, full_task("wk-1"));
        // Closed in the tracker, kept for its local work: not a row.
        let mut closed = full_task("wk-2");
        closed["tracker"]["status"] = json!("closed");
        put_task(&t.0, closed);
        // Local work whose tracker record baton has not read yet: a row, saying so.
        put_task(
            &t.0,
            json!({"schema": 2, "leaf": "wk-3", "context": "work", "kind": "task",
                   "agent": "claude-code", "repo": "widgets", "branch": "wk-3-x",
                   "worktree": "/wt/wk-3", "tracker": null, "decisions": null, "branches": null,
                   "last_prompt": null, "last_message": null, "last_tool": null,
                   "last_activity": {"at": AT, "what": "created", "source": "skill:start"},
                   "workflow": null, "created_at": AT, "updated_at": AT}),
        );
        let s = l.load_blocking(false);
        assert!(s.errors.is_empty(), "{:?}", s.errors);
        assert_eq!(s.me.get("work").map(String::as_str), Some("Sam Lee"));
        assert_eq!(s.backlog.get("work"), Some(&11));
        assert_eq!(s.observed.get("work"), Some(&Some(AT.to_string())));
        let ids: Vec<&str> = s.tasks.iter().map(|j| j.task.id.as_str()).collect();
        assert_eq!(ids, ["wk-1", "wk-3"]);

        let j = &s.tasks[0];
        assert_eq!(j.task.title, "Export the report as CSV");
        assert_eq!(j.decisions.len(), 1, "a resolved decision is not shown");
        assert_eq!(
            j.decisions[0].recommendation.as_deref(),
            Some("2) semicolon")
        );
        assert_eq!(j.decisions[0].pending_question.as_deref(), Some("why?"));
        let pr = j.pr.as_ref().unwrap();
        assert_eq!((pr.number.as_str(), pr.state.as_str()), ("91", "OPEN"));
        assert_eq!(pr.review_decision.as_deref(), Some("APPROVED"));
        assert_eq!(
            (pr.checks.pass, pr.checks.fail, pr.checks.pending),
            (1, 1, 1)
        );
        assert_eq!(
            pr.checks.failing_url.as_deref(),
            Some("https://ci.example/2")
        );
        assert_eq!(
            pr.checks.latest_url.as_deref(),
            Some("https://ci.example/2")
        );
        assert_eq!(j.review_waiting.as_deref(), Some("review requested"));
        assert_eq!(
            j.badge,
            Badge::NeedsYou,
            "an open decision outranks the review"
        );
        assert_eq!(
            j.waiting_text().as_deref(),
            Some("waiting on the release until 2026-12-10")
        );
        assert_eq!(j.observed.pr.as_deref(), Some("2026-12-03T20:15:43Z"));
        assert_eq!(j.observed.review.as_deref(), Some("2026-12-03T20:15:45Z"));

        let u = &s.tasks[1];
        assert_eq!(u.task.title, "(not read yet)");
        assert_eq!(
            u.worktrees(),
            ["/wt/wk-3"],
            "its local worktree is a branch"
        );
        assert_eq!(u.observed, Observed::default());
    }

    /// The contract: every field fermata shows of a task either is copied from its state file
    /// (and changes with it), or is named here as fermata's own (derived, or from a source
    /// that is not the tracker or the forge). A new API field has to be placed in one of the two.
    #[test]
    fn every_displayed_field_exists_in_the_files() {
        let (t, l) = state_rig("contract");
        put_summary(&t.0);
        let file = full_task("wk-1");
        put_task(&t.0, file.clone());
        let s = l.load_blocking(false);
        let api = serde_json::to_value(crate::project::task(
            &s.tasks[0],
            None,
            None,
            0,
            chrono::Utc::now(),
        ))
        .unwrap();
        // (API pointer, task file pointer): the value shown is the file's.
        let copied: &[(&str, &str)] = &[
            ("/id", "/leaf"),
            ("/context", "/context"),
            ("/title", "/tracker/title"),
            ("/assignee", "/tracker/assignee"),
            ("/priority", "/tracker/priority"),
            ("/labels", "/tracker/labels"),
            ("/parent", "/tracker/parent"),
            ("/ancestors/0/id", "/tracker/ancestors/0/id"),
            ("/ancestors/0/title", "/tracker/ancestors/0/title"),
            ("/ancestors/0/type", "/tracker/ancestors/0/type"),
            ("/ancestors/0/status", "/tracker/ancestors/0/status"),
            (
                "/ancestors/0/external_ref",
                "/tracker/ancestors/0/external_ref",
            ),
            ("/ancestors_truncated", "/tracker/ancestors_truncated"),
            ("/remote/ref", "/tracker/remote/ref"),
            ("/remote/from", "/tracker/remote/from"),
            ("/state/state", "/tracker/state/state"),
            ("/state/why", "/tracker/state/why"),
            ("/state/by", "/tracker/state/by"),
            ("/state/at", "/tracker/state/at"),
            ("/decisions/0/id", "/decisions/items/0/id"),
            ("/decisions/0/text", "/decisions/items/0/question"),
            ("/decisions/0/options", "/decisions/items/0/options"),
            ("/decisions/0/status", "/decisions/items/0/status"),
            ("/decisions/0/asked_at", "/decisions/items/0/asked_at"),
            (
                "/decisions/0/pending_question",
                "/decisions/items/0/pending_question/text",
            ),
            ("/branches/0/repo", "/branches/items/0/repo"),
            ("/branches/0/branch", "/branches/items/0/branch"),
            ("/branches/0/worktree", "/branches/items/0/worktree"),
            ("/branches/0/status", "/branches/items/0/status"),
            ("/branches/0/pr", "/branches/items/0/pr"),
            ("/branches/0/pr_url", "/branches/items/0/pr_url"),
            ("/pr/url", "/branches/items/0/change/url"),
            ("/pr/is_draft", "/branches/items/0/change/draft"),
            (
                "/pr/checks/failing_url",
                "/branches/items/0/change/checks/runs/1/url",
            ),
            ("/review_waiting", "/review/why"),
            ("/observed/tracker", "/tracker/observed_at"),
            ("/observed/decisions", "/decisions/observed_at"),
            ("/observed/branches", "/branches/observed_at"),
            ("/observed/pr", "/branches/items/0/change/observed_at"),
            ("/observed/review", "/review/observed_at"),
        ];
        for (a, f) in copied {
            let fv = file
                .pointer(f)
                .unwrap_or_else(|| panic!("{f} is not in the task file"));
            assert_eq!(api.pointer(a), Some(fv), "{a} shows {f}");
        }
        // Copied with the forge's spelling made the API's: upper case, a number as text, the
        // recommendation naming its option, the runs counted.
        let derived_from_files: &[(&str, &str)] = &[
            ("/pr/number", "/branches/items/0/change/number"),
            ("/pr/state", "/branches/items/0/change/state"),
            (
                "/pr/review_decision",
                "/branches/items/0/change/review_decision",
            ),
            ("/pr/checks/pass", "/branches/items/0/change/checks/runs"),
            ("/pr/checks/fail", "/branches/items/0/change/checks/runs"),
            ("/pr/checks/pending", "/branches/items/0/change/checks/runs"),
            (
                "/pr/checks/latest_url",
                "/branches/items/0/change/checks/runs",
            ),
            ("/pr/checks/summary", "/branches/items/0/change/checks/runs"),
            (
                "/decisions/0/recommendation",
                "/decisions/items/0/recommendation",
            ),
            ("/decisions/0/answer", "/decisions/items/0/answer"),
            ("/decisions/0/answered_at", "/decisions/items/0/answered_at"),
            ("/state/on", "/tracker/state/on"),
            ("/state/until", "/tracker/state/until"),
            ("/state/next", "/tracker/state/next"),
            ("/state/text", "/tracker/state"),
            ("/state/badge", "/tracker/state/state"),
            ("/review_unknown", "/review/pending"),
            ("/kept_open", "/branches/items/0/keep_task_open"),
            ("/waiting", "/branches/items/0/waiting_on"),
            ("/needs_you", "/decisions/items/0/status"),
            ("/mine", "/tracker/assignee"),
            ("/last_change", "/last_activity/at"),
            // The newer of the file's last_activity and the tracker's updated_at.
            ("/last_activity/at", "/last_activity/at"),
            ("/last_activity/what", "/last_activity/what"),
            ("/last_activity/source", "/last_activity/source"),
            ("/badge", "/tracker/state/state"),
            ("/badge_text", "/tracker/state/state"),
        ];
        for (a, f) in derived_from_files {
            assert!(api.pointer(a).is_some(), "{a} is not in the API");
            assert!(
                file.pointer(f).is_some(),
                "{a}: {f} is not in the task file"
            );
        }
        // Not from the task file: fermata's own, or another source than the tracker and forge.
        let own: &[&str] = &[
            "/rank", // its place in fermata's order
            "/pin_rank",
            "/pins",       // the context's fermata.yaml
            "/session_id", // the session files
            "/launch",     // the launch records
            "/workers",    // the event logs
            "/progress",   // the adapter's progress files
            "/ticket_key",
            "/ticket_url",
            "/ticket",
            "/ticket_error",
            "/ticket_stale", // the adapter
            "/pr_error",
            "/pr_stale",
            "/review_stale", // always null
            "/decisions/0/key",
            "/decisions/0/prompt",
            "/decisions/0/prompt_row",
            "/decisions/0/pane_only",
            "/decisions/0/label_missing", // fermata's view of a decision
        ];
        // Every leaf of the API task is placed in one of the three lists.
        let placed = |p: &str| {
            let under = |x: &&str| p == *x || p.starts_with(&format!("{x}/"));
            copied.iter().map(|c| c.0).any(|x| under(&x))
                || derived_from_files.iter().map(|c| c.0).any(|x| under(&x))
                || own.iter().any(under)
        };
        fn leaves(v: &Value, at: String, out: &mut Vec<String>) {
            match v {
                Value::Object(m) if !m.is_empty() => {
                    for (k, v) in m {
                        leaves(v, format!("{at}/{k}"), out)
                    }
                }
                Value::Array(a) if !a.is_empty() && a[0].is_object() => {
                    leaves(&a[0], format!("{at}/0"), out)
                }
                _ => out.push(at),
            }
        }
        let mut all = vec![];
        leaves(&api, String::new(), &mut all);
        let loose: Vec<&String> = all.iter().filter(|p| !placed(p)).collect();
        assert!(loose.is_empty(), "shown but not placed: {loose:?}");
        // And a field copied from the file changes when the file does.
        let mut moved = file.clone();
        moved["tracker"]["title"] = json!("Renamed");
        moved["branches"]["items"][0]["change"]["state"] = json!("merged");
        put_task(&t.0, moved);
        let s = l.load_blocking(false);
        assert_eq!(s.tasks[0].task.title, "Renamed");
        assert_eq!(s.tasks[0].pr.as_ref().unwrap().state, "MERGED");
    }

    /// No tracker, no forge, no network, no baton: the files still show everything, with their
    /// age; a failed `frontend.sh version` is an error line and a health row, not an empty view.
    #[test]
    fn works_with_no_baton_at_all() {
        let (t, mut l) = state_rig("offline");
        l.probe_frontend = true;
        put_summary(&t.0);
        put_task(&t.0, full_task("wk-1"));
        let s = l.load_blocking(false);
        assert_eq!(s.tasks.len(), 1);
        assert!(
            s.errors.iter().any(|e| e.contains("baton not found")),
            "{:?}",
            s.errors
        );
        let h = s
            .health
            .iter()
            .find(|r| r.source == Source::Frontend)
            .unwrap();
        assert!(h.degraded);
        let st = s.health.iter().find(|r| r.source == Source::State).unwrap();
        assert!(!st.degraded);
        assert_eq!(
            st.health.data_at,
            crate::util::parse_ts(AT),
            "its age is baton's read"
        );
        assert!(l.ask_refresh("work", None).is_err());
    }

    #[test]
    fn a_bad_file_is_reported_and_the_rest_shown() {
        let (t, l) = state_rig("bad");
        put_task(&t.0, full_task("wk-1"));
        let dir = t.0.join("work/tasks");
        std::fs::write(dir.join("bad.json"), "{").unwrap();
        std::fs::write(dir.join("later.json"), r#"{"schema": 3}"#).unwrap();
        std::fs::write(dir.join("old.json"), r#"{"schema": 1, "leaf": "old"}"#).unwrap();
        let s = l.load_blocking(false);
        assert_eq!(s.tasks.len(), 1);
        let st = s.health.iter().find(|r| r.source == Source::State).unwrap();
        assert!(st.degraded, "a newer schema and a broken file are reported");
        assert!(
            st.health
                .last_error
                .as_ref()
                .unwrap()
                .message
                .starts_with("2 of the files"),
            "{:?}",
            st.health.last_error
        );
        assert_eq!(
            s.observed.get("work"),
            Some(&None),
            "no context.json: not read yet"
        );
    }

    #[test]
    fn one_task_is_re_read_from_its_file() {
        let (t, l) = state_rig("one");
        put_task(&t.0, full_task("wk-1"));
        let c = Context::named("work");
        assert_eq!(
            l.reload_one(&c, "wk-1", &[], false).unwrap().task.id,
            "wk-1"
        );
        assert!(l.reload_one(&c, "wk-9", &[], false).is_none(), "gone");
        let ds = decisions_in_state(&t.0, "work", "wk-1").unwrap();
        assert_eq!(ds.len(), 2, "resolved ones included");
        assert_eq!(ds[1].status, DecisionStatus::Resolved);
    }
}
