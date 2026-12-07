//! Routing typed input: live session pane, else the orchestrator pane, and always a note. A
//! task whose agent was launched but hasn't started asks first (`Outcome::NotStarted`).
//! Panes are found by process (`panes::resolve`), never by a recorded address alone. How text
//! is typed depends on the session's agent (`typing`).
use crate::baton::Frontend;
use crate::delivery::{self, Delivery, State};
use crate::log;
use crate::model::{Launch, LaunchState, Session};
use crate::notes::answer_note;
use crate::panes::{self, PaneRef, PaneTable, Use};
use crate::sessions::same_path;
use crate::store::Store;
use crate::util::run_cmd;
use anyhow::{Result, bail};
use std::sync::Mutex;
use std::time::Duration;

pub trait Tmux: Send + Sync {
    /// Every pane and the pid → ppid map, reused when younger than `max_age`.
    fn pane_table(&self, max_age: Duration) -> Result<PaneTable>;
    /// Type `text` literally into the pane, then press Enter. `clear` sends C-u first.
    fn send_text(&self, pane_id: &str, text: &str, clear: bool) -> Result<()>;
}

pub struct RealTmux;

fn tmux(args: &[&str]) -> Result<String> {
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let out = run_cmd("tmux", &a, None, &[], None, Duration::from_secs(3))?;
    if !out.ok() {
        bail!("tmux {}: {}", args[0], out.stderr.trim());
    }
    Ok(out.stdout)
}

/// tmux ends a command at an argument's final `;` unless it is escaped.
fn literal(text: &str) -> String {
    match text.strip_suffix(';') {
        Some(t) => format!("{t}\\;"),
        None => text.into(),
    }
}

impl Tmux for RealTmux {
    fn pane_table(&self, max_age: Duration) -> Result<PaneTable> {
        panes::real_table(max_age)
    }
    fn send_text(&self, pane_id: &str, text: &str, clear: bool) -> Result<()> {
        if clear {
            tmux(&["send-keys", "-t", pane_id, "C-u"])?;
        }
        tmux(&["send-keys", "-t", pane_id, "-l", "--", &literal(text)])?;
        tmux(&["send-keys", "-t", pane_id, "Enter"])?;
        Ok(())
    }
}

/// Reads the real pane table; records what would have been sent and touches nothing.
#[derive(Default)]
pub struct DryRunTmux {
    pub sent: Mutex<Vec<String>>,
}

impl Tmux for DryRunTmux {
    fn pane_table(&self, max_age: Duration) -> Result<PaneTable> {
        panes::real_table(max_age)
    }
    fn send_text(&self, pane_id: &str, text: &str, clear: bool) -> Result<()> {
        let c = if clear { " (after C-u)" } else { "" };
        let line = format!("dry-run send-keys -t {pane_id}{c}: {text}");
        log::warn(&line);
        self.sent.lock().unwrap().push(line);
        Ok(())
    }
}

/// How an agent takes text typed into its pane: "Per agent" under "Answer delivery".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Typing {
    /// Text typed while it works waits for the turn to end (Claude Code). Otherwise it would
    /// change the running turn (kiro steers it), so fermata holds it until the session is idle.
    pub queues_while_busy: bool,
    /// `C-u` is known to clear its input line.
    pub clear_first: bool,
}

/// The rules for an agent. An unknown one gets the cautious row.
pub fn typing(agent: &str) -> Typing {
    match agent {
        // Sessions from before the agent was recorded were all Claude Code.
        "claude-code" | "" => Typing {
            queues_while_busy: true,
            clear_first: true,
        },
        _ => Typing {
            queues_while_busy: false,
            clear_first: false,
        },
    }
}

/// Why text for this session must wait rather than be typed now: a dialog that would eat it, or
/// an agent that is busy and would take it into its running turn.
pub fn must_wait(s: &Session) -> Option<String> {
    if let Some(d) = delivery::open_prompt(s) {
        return Some(d);
    }
    (s.status == "working" && !typing(&s.agent).queues_while_busy).then(|| {
        let who = if s.agent.is_empty() {
            "the agent"
        } else {
            &s.agent
        };
        format!("busy ({who} would take it into its running turn)")
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Session(Box<Session>),
    Orchestrator(Box<Session>),
    /// The task's agent was launched and its session hasn't started. Nothing is typed into its
    /// pane, and input goes to `home` (the orchestrator) only once the user says so.
    NotStarted {
        launch: Box<Launch>,
        home: Option<Box<Session>>,
    },
    NoteOnly {
        reason: String,
    },
}

impl Route {
    /// The session input is typed into; none for a launch, which needs a yes first.
    pub fn session(&self) -> Option<&Session> {
        match self {
            Route::Session(s) | Route::Orchestrator(s) => Some(s),
            Route::NotStarted { .. } | Route::NoteOnly { .. } => None,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Route::Session(_) => "session",
            Route::Orchestrator(_) => "orchestrator",
            Route::NotStarted { .. } => "launch",
            Route::NoteOnly { .. } => "note",
        }
    }
}

/// `plan_task` for no task id: by worktree alone.
#[cfg(test)]
pub fn plan(worktrees: &[&str], workspace: &str, sessions: &[Session]) -> Route {
    plan_task(("", ""), worktrees, workspace, sessions, &[])
}

/// The task's live session (on the task, or in one of its worktrees); else, when its agent was
/// launched and hasn't started, that launch; else the orchestrator (in the context's workspace
/// dir), else note only.
pub fn plan_task(
    task: (&str, &str),
    worktrees: &[&str],
    workspace: &str,
    sessions: &[Session],
    launches: &[Launch],
) -> Route {
    let live = |s: &&Session| !s.closed && (s.tmux_target.is_some() || s.claude_pid.is_some());
    let (context, id) = task;
    let on_task = |s: &&Session| s.context == context && s.leaf.as_deref() == Some(id);
    let in_tree = |s: &&Session| worktrees.iter().any(|w| same_path(&s.worktree, w));
    let found = sessions
        .iter()
        .filter(live)
        .find(on_task)
        .or_else(|| sessions.iter().filter(live).find(in_tree));
    if let Some(s) = found {
        return Route::Session(Box::new(s.clone()));
    }
    let home = sessions
        .iter()
        .filter(live)
        .find(|s| same_path(&s.worktree, workspace))
        .map(|s| Box::new(s.clone()));
    let live: Vec<Session> = sessions.iter().filter(live).cloned().collect();
    if let Some(l) = crate::sessions::launch_for(launches, &live, context, id, worktrees) {
        return Route::NotStarted {
            launch: Box::new(l.clone()),
            home,
        };
    }
    if let Some(s) = home {
        return Route::Orchestrator(s);
    }
    Route::NoteOnly {
        reason: "no orchestrator session found; note kept for the next sweep".into(),
    }
}

/// What typing into a pane needs a yes to: which pane, and what it is doing.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct Ask {
    pub pane_id: String,
    pub target: String,
    pub status: String,
}

/// What sending to a task whose agent hasn't started needs a yes to: the home session (or a
/// note only, with none) instead of its own. Nothing is ever typed into the launch's pane.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct NotStarted {
    pub task: String,
    pub state: LaunchState,
    /// The launch's pane while it is there: what the user may open instead.
    pub pane_id: Option<String>,
    pub pane: String,
    /// The home session and its pane; none: a yes keeps a note only.
    pub home: Option<(String, String)>,
    /// What typing into the home pane would itself need a yes to; the one yes covers it.
    pub home_ask: Option<Ask>,
}

impl NotStarted {
    /// The question put to the user.
    pub fn prompt(&self) -> String {
        let open = match self.pane_id {
            Some(_) => "open the pane, or ",
            None => "",
        };
        let to = match (&self.home, &self.home_ask) {
            (Some(_), Some(a)) => format!("send to the home session ({}, {})", a.target, a.status),
            (Some((_, pane)), None) => format!("send to the home session ({pane})"),
            (None, _) => "keep it as a note only (no home session)".into(),
        };
        format!(
            "{}: session not started ({}) — {open}{to}?",
            self.task,
            self.state.text()
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The target pane may not take the text as a prompt; ask the user before typing into it.
    NeedsConfirm(Ask),
    /// The task's agent hasn't started: ask whether to send to the home session instead.
    NotStarted(Box<NotStarted>),
    Delivered {
        summary: String,
    },
}

/// Input that answers, or asks about, one tracker decision.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub decision: String,
    /// Sent with the ask key: a question whatever the text ends with.
    pub ask: bool,
}

impl Reply {
    /// `question` (keeps the decision open) for the ask key or text ending in `?`, else `answer`.
    pub fn kind(&self, text: &str) -> &'static str {
        if self.ask || text.trim_end().ends_with('?') {
            "question"
        } else {
            "answer"
        }
    }
}

/// One answer to route.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub context: String,
    pub task_id: String,
    pub text: String,
    /// What the user said yes to.
    pub confirmed: Option<Ask>,
    /// The user chose the home session over a task's agent that hasn't started: this one.
    pub to_home: Option<NotStarted>,
    /// A resend of this delivery: typed again, no second tracker note.
    pub resend_of: Option<String>,
    /// Recorded with the tracker's `reply` verb instead of an ANSWER note.
    pub reply: Option<Reply>,
    /// The key of the legacy decision it answers, named in the ANSWER note.
    pub note_key: Option<String>,
}

/// A session's state as its file says now, by context and id; `None` when there is none.
pub type Fresh = Box<dyn Fn(&str, &str) -> Option<Session> + Send + Sync>;

pub struct Router {
    pub tmux: Box<dyn Tmux>,
    pub dry_run: bool,
    /// Delivery records; `None` keeps none.
    pub store: Option<Store>,
    pub fresh: Fresh,
}

/// The session's state file, converted.
pub fn read_session(context: &str, id: &str) -> Option<Session> {
    let root = crate::state::root()?;
    let s = crate::state::read_session(&root, context, id)?;
    let qs = crate::state::with_index(|i| {
        s.waiting
            .as_ref()
            .map(|w| i.questions_at(id, &w.since))
            .unwrap_or_default()
    });
    Some(crate::state::convert(
        &s,
        &qs.unwrap_or_default(),
        baton_state::pid_alive,
    ))
}

impl Router {
    pub fn new(dry_run: bool) -> Self {
        let tmux: Box<dyn Tmux> = if dry_run {
            Box::new(DryRunTmux::default())
        } else {
            Box::new(RealTmux)
        };
        Self {
            tmux,
            dry_run,
            // Tests never touch the real store or state directory.
            store: (!dry_run && !cfg!(test)).then(Store::open),
            fresh: if cfg!(test) {
                Box::new(|_, _| None)
            } else {
                Box::new(read_session)
            },
        }
    }

    /// The session as its state file says now: the snapshot's copy can lag a dialog opening.
    fn fresh(&self, s: &Session) -> Session {
        self.read_session(&s.context, &s.session_id)
            .map(|mut f| {
                f.description.clone_from(&s.description);
                f
            })
            .unwrap_or_else(|| s.clone())
    }

    fn read_session(&self, context: &str, id: &str) -> Option<Session> {
        (self.fresh)(context, id)
    }

    /// Type into the pane unless it is at a dialog, and say what happened in `d`.
    fn attempt(&self, d: &mut Delivery, s: &Session, p: &PaneRef) {
        d.session_id = s.session_id.clone();
        d.pane = p.label();
        d.pane_id = p.id.clone();
        if let Some(what) = p.is_agent().then(|| must_wait(s)).flatten() {
            d.state = State::Held;
            d.detail = what;
            return;
        }
        let clear = p.is_agent() && typing(&s.agent).clear_first;
        match self.type_into(p, &d.payload, clear) {
            Ok(_) => {
                d.state = if s.status == "working" {
                    State::Queued
                } else {
                    State::Delivered
                };
                d.detail.clear();
                d.sent_at = Some(crate::store::now());
            }
            Err(e) => {
                log::error(format!("send to {}: {e}", p.id));
                d.state = State::Failed;
                d.detail = e.to_string();
            }
        }
    }

    fn summary(&self, d: &Delivery) -> String {
        let dry = if self.dry_run { "dry-run: " } else { "" };
        match d.state {
            State::Delivered => format!("{dry}sent to {} [{}]", d.pane, d.pane_id),
            State::Queued => format!("{dry}queued for {} [{}] (busy)", d.pane, d.pane_id),
            State::Held => format!("held: {} is at {}; sends when it closes", d.pane, d.detail),
            State::NoteOnly => d.detail.clone(),
            State::Failed => format!("send to {} failed: {}", d.pane, d.detail),
        }
    }

    fn record(&self, d: &Delivery, what: &str) {
        if self.dry_run {
            log::warn(format!("dry-run {}", d.log_line(what)));
            return;
        }
        log::info(d.log_line(what));
        if let Some(st) = &self.store
            && let Err(e) = delivery::write(st, d)
        {
            log::error(format!("delivery {}: {e:#}", d.id));
        }
    }

    /// The session's pane right now (cached briefly).
    pub fn resolve(&self, s: &Session) -> Result<PaneRef> {
        panes::resolve(&self.tmux.pane_table(panes::CACHE_TTL)?, s, Use::Interact)
    }

    /// Where the session's pane is, for display: "(moved)" when it left the recorded address.
    pub fn pane_label(&self, s: &Session) -> String {
        match self.resolve(s) {
            Ok(p) => p.label(),
            Err(_) => s.tmux_target.clone().unwrap_or_default(),
        }
    }

    /// A pane not running the session's agent needs a yes: a busy program mixes the text with
    /// its own output, and a shell runs it. A yes covers only what was asked.
    fn needs_confirm(p: &PaneRef, status: &str, confirmed: Option<&Ask>) -> Option<Outcome> {
        let status = match status {
            "working" => status.to_string(),
            _ => format!("running {}", p.command),
        };
        (!p.is_agent())
            .then(|| Self::ask(p, status, confirmed))
            .flatten()
    }

    fn ask(p: &PaneRef, status: String, confirmed: Option<&Ask>) -> Option<Outcome> {
        let ask = Ask {
            pane_id: p.id.clone(),
            target: p.label(),
            status,
        };
        (confirmed != Some(&ask)).then_some(Outcome::NeedsConfirm(ask))
    }

    fn type_into(&self, p: &PaneRef, text: &str, clear: bool) -> Result<String> {
        // Two texts typed at once would mix their keys.
        let _typing = self.store.as_ref().map(Store::typing).transpose()?;
        self.tmux.send_text(&p.id, text, clear)?;
        Ok(format!(
            "{}sent to {} [{}]",
            if self.dry_run { "dry-run: " } else { "" },
            p.label(),
            p.id
        ))
    }

    /// Take the delivery a resend replaces, before typing: only one resend of it may go on.
    fn claim(&self, req: &Request, new: &Delivery) -> Result<()> {
        let (Some(old), Some(st), false) = (&req.resend_of, &self.store, self.dry_run) else {
            return Ok(());
        };
        let taken = delivery::update(st, old, |o| {
            let free = o.superseded_by.is_none() && o.received_at.is_none();
            if free {
                o.superseded_by = Some(new.id.clone());
            }
            free
        })?;
        if !taken {
            bail!("{old} was received or resent meanwhile");
        }
        Ok(())
    }

    /// What a launch route asks: its state now, its pane if still there, the home session.
    fn not_started(&self, task: &str, l: &Launch, home: Option<&Session>) -> NotStarted {
        let home_ask = home.and_then(|h| {
            let p = self.resolve(h).ok()?;
            match Self::needs_confirm(&p, &self.fresh(h).status, None)? {
                Outcome::NeedsConfirm(a) => Some(a),
                _ => None,
            }
        });
        NotStarted {
            task: task.into(),
            state: l.state(chrono::Utc::now()),
            pane_id: l.open_pane().map(str::to_string),
            pane: l.tmux_target.clone().unwrap_or_default(),
            home: home.map(|h| (h.session_id.clone(), self.pane_label(h))),
            home_ask,
        }
    }

    pub fn deliver(&self, tracker: &dyn Frontend, req: &Request, route: &Route) -> Result<Outcome> {
        let text = crate::util::one_line(&req.text);
        if text.is_empty() {
            bail!("nothing to send");
        }
        // Never typed into a launching pane; the home session only on a yes to what is so now.
        let instead;
        let mut confirmed = req.confirmed.clone();
        let route = match route {
            Route::NotStarted { launch, home } => {
                let ask = self.not_started(&req.task_id, launch, home.as_deref());
                if req.to_home.as_ref() != Some(&ask) {
                    return Ok(Outcome::NotStarted(Box::new(ask)));
                }
                confirmed = confirmed.or(ask.home_ask);
                instead = match home {
                    Some(h) => Route::Orchestrator(h.clone()),
                    None => Route::NoteOnly {
                        reason: "session not started and no home session; note only".into(),
                    },
                };
                &instead
            }
            r => r,
        };
        let task_id = req.task_id.as_str();
        let reply = req
            .reply
            .as_ref()
            .map(|r| (r.decision.as_str(), r.kind(&text)));
        // A decision reply names its decision on every route: a session may have several queued.
        let payload = match (route, reply) {
            (_, Some((did, kind))) => format!("[fermata {task_id} {did} {kind}] {text}"),
            (Route::Orchestrator(_), None) => format!("[fermata {task_id}] {text}"),
            _ => text.clone(),
        };
        let mut d = Delivery::new(&req.context, task_id, &text, &payload, route.name());
        d.resend_of = req.resend_of.clone();
        d.decision = reply.map(|(did, _)| did.to_string());
        d.kind = reply.map(|(_, k)| k.to_string());
        match route.session().map(|s| (self.fresh(s), self.resolve(s))) {
            Some((s, Ok(p))) => {
                if let Some(o) = Self::needs_confirm(&p, &s.status, confirmed.as_ref()) {
                    return Ok(o);
                }
                self.claim(req, &d)?;
                self.attempt(&mut d, &s, &p);
            }
            Some((s, Err(e))) => {
                self.claim(req, &d)?;
                d.session_id = s.session_id.clone();
                d.state = State::NoteOnly;
                d.detail = format!("{e}; note only");
            }
            None => {
                self.claim(req, &d)?;
                d.state = State::NoteOnly;
                if let Route::NoteOnly { reason } = route {
                    d.detail = reason.clone();
                }
            }
        }
        let mut parts = vec![self.summary(&d)];
        // Say so whenever it did not reach the task's own session, not only in the note.
        match (route, req.to_home.is_some()) {
            (Route::Orchestrator(_), true) => {
                parts.insert(0, "session not started; to the home session instead".into())
            }
            (Route::Orchestrator(_), false) => {
                parts.insert(0, "no session of its own; to the orchestrator".into())
            }
            _ => {}
        }
        if let Some(old) = &req.resend_of {
            parts.push(format!("resend of {old}"));
        } else if let Some((did, kind)) = reply {
            // A decision reply is recorded against the decision; a note could hide nothing.
            if self.dry_run {
                log::warn(format!("dry-run reply {task_id} {did} {kind}: {text}"));
                parts.push(format!("{kind} (dry-run)"));
            } else {
                match tracker.reply(task_id, did, kind, &text) {
                    Ok(()) => parts.push(format!("recorded as {kind}")),
                    Err(e) => {
                        log::error(format!("reply {task_id} {did}: {e}"));
                        parts.push(format!("reply failed: {e}"))
                    }
                }
            }
        } else {
            let ts = chrono::Utc::now().format("%Y-%m-%dT%H:%MZ").to_string();
            let note = answer_note(&ts, &d.note_outcome(), req.note_key.as_deref(), &text);
            if self.dry_run {
                log::warn(format!("dry-run note {task_id}: {note}"));
                parts.push("note (dry-run)".into());
            } else {
                match tracker.note(task_id, &note) {
                    Ok(()) => parts.push("noted".into()),
                    Err(e) => {
                        log::error(format!("note {task_id}: {e}"));
                        parts.push(format!("note failed: {e}"))
                    }
                }
            }
        }
        self.record(
            &d,
            if req.resend_of.is_some() {
                "resent"
            } else {
                "routed"
            },
        );
        Ok(Outcome::Delivered {
            summary: parts.join("; "),
        })
    }

    /// Send a held delivery once its pane has left the dialog. Under the store lock, so two
    /// fermata instances never both send it. Returns what happened, or `None` if still held.
    pub fn release(&self, id: &str) -> Option<String> {
        let st = self.store.as_ref()?;
        // Read before taking the store lock: the session read takes the state index, and the
        // index is never taken while a file lock is held (see `state::with_index`).
        let held = delivery::read(st, id).filter(|d| d.state == State::Held)?;
        let fresh = self
            .read_session(&held.context, &held.session_id)
            .filter(|s| !s.closed);
        // Its question was answered in the pane meanwhile: typing it would be a new prompt.
        let answered = held
            .decision
            .as_deref()
            .and_then(|x| crate::prompts::read(st, x))
            .is_some_and(|m| m.answer.is_some());
        let mut out = None;
        let r = delivery::update(st, id, |d| {
            if d.state != State::Held {
                return false;
            }
            if answered {
                d.state = State::NoteOnly;
                d.detail = "answered in the session".into();
                out = Some(format!("{}: {}", d.task, d.detail));
                return true;
            }
            let Some(s) = fresh else {
                d.state = State::NoteOnly;
                d.detail = "its session ended while the answer was held".into();
                out = Some(format!("{}: {}", d.task, d.detail));
                return true;
            };
            let p = match self.resolve(&s) {
                Ok(p) => p,
                Err(e) => {
                    d.state = State::NoteOnly;
                    d.detail = format!("{e}; note only");
                    out = Some(format!("{}: {}", d.task, d.detail));
                    return true;
                }
            };
            // Nobody is there to say yes to typing into what replaced the agent.
            if !p.is_agent() {
                d.state = State::NoteOnly;
                d.detail = format!("{} no longer runs its agent; note only", p.label());
                out = Some(format!("{}: {}", d.task, d.detail));
                return true;
            }
            if must_wait(&s).is_some() {
                return false;
            }
            self.attempt(d, &s, &p);
            out = Some(format!("{}: {}", d.task, self.summary(d)));
            true
        });
        match r {
            Ok(true) => {
                if let Some(d) = delivery::read(st, id) {
                    log::info(d.log_line("released"));
                }
                out
            }
            Ok(false) => None,
            Err(e) => {
                log::error(format!("release delivery {id}: {e:#}"));
                None
            }
        }
    }

    /// Quick reply straight to a session pane (Sessions view), no task attached. It may be meant
    /// for an open dialog, so that asks instead of holding the text.
    pub fn send_to_pane(
        &self,
        s: &Session,
        text: &str,
        confirmed: Option<&Ask>,
    ) -> Result<Outcome> {
        let s = self.fresh(s);
        let p = self.resolve(&s)?;
        let asked = match must_wait(&s).filter(|_| p.is_agent()) {
            Some(why) => Self::ask(&p, format!("at {why}"), confirmed),
            None => Self::needs_confirm(&p, &s.status, confirmed),
        };
        if let Some(o) = asked {
            return Ok(o);
        }
        let clear = p.is_agent() && typing(&s.agent).clear_first;
        let summary = self.type_into(&p, &crate::util::one_line(text), clear)?;
        Ok(Outcome::Delivered { summary })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::core::tests::FakeFrontend;
    use crate::panes::tests::{pane, table};
    use std::sync::Arc;

    pub type Sent = Arc<Mutex<Vec<(String, String, bool)>>>;

    /// Panes: orchestrator `o:1.2` = %2 (shell 20, claude 21) in /ws; task session `a:1.1` = %1
    /// (shell 10, claude 11) in /wt/a; a plain zsh %9 at `o:1.3` in /other.
    #[derive(Default)]
    struct FakeTmux {
        sent: Sent,
        table: PaneTable,
    }

    impl Tmux for FakeTmux {
        fn pane_table(&self, _max_age: Duration) -> Result<PaneTable> {
            Ok(self.table.clone())
        }
        fn send_text(&self, t: &str, text: &str, clear: bool) -> Result<()> {
            self.sent
                .lock()
                .unwrap()
                .push((t.into(), text.into(), clear));
            Ok(())
        }
    }

    fn std_table() -> PaneTable {
        table(
            vec![
                pane("%1", 10, "a:1.1", "claude", "/wt/a"),
                pane("%2", 20, "o:1.2", "claude", "/ws"),
                pane("%9", 90, "o:1.3", "zsh", "/other"),
            ],
            &[(11, 10), (21, 20), (10, 1), (20, 1), (90, 1)],
        )
    }

    pub fn sess(wt: &str, target: &str, pid: Option<i64>, status: &str) -> Session {
        Session {
            worktree: wt.into(),
            tmux_target: Some(target.into()),
            claude_pid: pid,
            status: status.into(),
            ..Default::default()
        }
    }

    fn router_with(table: PaneTable) -> (Router, Sent) {
        let t = FakeTmux {
            table,
            ..Default::default()
        };
        let sent = t.sent.clone();
        (
            Router {
                tmux: Box::new(t),
                dry_run: false,
                store: None,
                fresh: Box::new(|_, _| None),
            },
            sent,
        )
    }

    fn router() -> (Router, Sent) {
        router_with(std_table())
    }

    fn req(task: &str, text: &str, confirmed: Option<Ask>) -> Request {
        Request {
            task_id: task.into(),
            text: text.into(),
            confirmed,
            ..Default::default()
        }
    }

    fn asked(o: Outcome) -> Ask {
        match o {
            Outcome::NeedsConfirm(a) => a,
            o => panic!("{o:?}"),
        }
    }

    /// A router over `std_table()` keeping delivery records in a scratch store.
    pub fn stored_router(name: &str) -> (Router, Sent, crate::store::tests::Scratch) {
        let sc = crate::store::tests::scratch(name);
        let (mut r, sent) = router();
        r.store = Some(sc.1.clone());
        let dir = sc.1.root.join("fresh");
        r.fresh = Box::new(move |_, id| {
            let b = std::fs::read(dir.join(format!("{id}.json"))).ok()?;
            serde_json::from_slice(&b).ok()
        });
        (r, sent, sc)
    }

    /// What the stored router's `fresh` reads for `s`'s id, as if its state file said so.
    pub fn put_session(st: &Store, s: &Session) {
        let dir = st.root.join("fresh");
        std::fs::create_dir_all(&dir).unwrap();
        let b = serde_json::to_vec(s).unwrap();
        std::fs::write(dir.join(format!("{}.json", s.session_id)), b).unwrap();
    }

    pub fn ids(s: &str, mut x: Session) -> Session {
        x.session_id = s.into();
        x
    }

    #[test]
    fn answers_record_their_outcome_on_the_note_and_the_delivery() {
        let (r, sent, sc) = stored_router("route-outcome");
        let tr = FakeFrontend::default();
        let s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "working"));
        put_session(&sc.1, &s);
        r.deliver(
            &tr,
            &req("ctx-1", "go", None),
            &plan(&["/wt/a"], "/ws", &[s]),
        )
        .unwrap();
        assert_eq!(sent.lock().unwrap().len(), 1);
        let n = tr.notes.lock().unwrap()[0].1.clone();
        assert!(n.contains(", queued for a:1.1, re none): go"), "{n}");
        let d = &delivery::all(&sc.1)[0];
        assert_eq!((d.state, d.pane_id.as_str()), (State::Queued, "%1"));
        assert!(d.sent_at.is_some());
        r.deliver(&tr, &req("ctx-4", "x", None), &plan(&[], "/ws", &[]))
            .unwrap();
        assert!(
            tr.notes.lock().unwrap()[1]
                .1
                .contains(", note only, re none): x")
        );
        assert_eq!(delivery::all(&sc.1)[1].state, State::NoteOnly);
    }

    /// Input on a tracker decision is a reply, never an ANSWER note: a `?` or the ask key makes
    /// a question, and the orchestrator is told which decision and which kind.
    #[test]
    fn decision_input_is_a_reply_not_a_note() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(21), "idle")]);
        let rq = |task: &str, text: &str, ask| Request {
            reply: Some(Reply {
                decision: "d1a2b3c".into(),
                ask,
            }),
            ..req(task, text, None)
        };
        r.deliver(&tr, &rq("ctx-2", "Option 1: merge", false), &route)
            .unwrap();
        r.deliver(&tr, &rq("ctx-2", "what does 2 change? ", false), &route)
            .unwrap();
        let o = r
            .deliver(&tr, &rq("ctx-2", "explain the risk", true), &route)
            .unwrap();
        let kinds: Vec<String> = tr
            .replies
            .lock()
            .unwrap()
            .iter()
            .map(|x| x[2].clone())
            .collect();
        assert_eq!(kinds, ["answer", "question", "question"]);
        assert_eq!(tr.replies.lock().unwrap()[0][1], "d1a2b3c");
        assert!(tr.notes.lock().unwrap().is_empty(), "no ANSWER note");
        assert_eq!(
            sent.lock().unwrap()[0].1,
            "[fermata ctx-2 d1a2b3c answer] Option 1: merge"
        );
        assert!(
            matches!(o, Outcome::Delivered { summary } if summary.contains("recorded as question"))
        );
        // No session at all: the reply is still recorded.
        r.deliver(&tr, &rq("ctx-3", "yes", false), &plan(&[], "/x", &[]))
            .unwrap();
        assert_eq!(tr.replies.lock().unwrap().len(), 4);
    }

    /// A task's own session may hold several questions, so a reply names its decision there too;
    /// free input that replies to nothing goes as typed.
    #[test]
    fn a_session_reply_names_its_decision() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let route = plan(
            &["/wt/a"],
            "/ws",
            &[sess("/wt/a", "a:1.1", Some(11), "idle")],
        );
        assert!(matches!(route, Route::Session(_)));
        let rq = |text: &str| Request {
            reply: Some(Reply {
                decision: "d9e8f7a".into(),
                ask: false,
            }),
            ..req("ctx-1", text, None)
        };
        r.deliver(&tr, &rq("Option 2: wait"), &route).unwrap();
        r.deliver(&tr, &rq("why not 1?"), &route).unwrap();
        r.deliver(&tr, &req("ctx-1", "carry on", None), &route)
            .unwrap();
        let typed: Vec<String> = sent.lock().unwrap().iter().map(|x| x.1.clone()).collect();
        assert_eq!(
            typed,
            [
                "[fermata ctx-1 d9e8f7a answer] Option 2: wait",
                "[fermata ctx-1 d9e8f7a question] why not 1?",
                "carry on",
            ]
        );
        assert_eq!(tr.replies.lock().unwrap().len(), 2);
    }

    /// Keystrokes typed into an open dialog answer the dialog, not the session.
    #[test]
    fn a_pane_at_a_dialog_is_held_then_released_when_it_closes() {
        let (r, sent, sc) = stored_router("route-held");
        let tr = FakeFrontend::default();
        // The snapshot predates the dialog; routing must read the record fresh.
        let snap = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        let mut now = snap.clone();
        now.prompt_open = Some("AskUserQuestion".into());
        put_session(&sc.1, &now);
        let o = r
            .deliver(
                &tr,
                &req("ctx-1", "yes", None),
                &plan(&["/wt/a"], "/ws", &[snap]),
            )
            .unwrap();
        assert!(sent.lock().unwrap().is_empty());
        assert!(matches!(o, Outcome::Delivered { ref summary } if summary.starts_with("held:")));
        assert!(
            tr.notes.lock().unwrap()[0]
                .1
                .contains(", held for a:1.1, re none): yes")
        );
        let id = delivery::all(&sc.1)[0].id.clone();
        assert_eq!(r.release(&id), None, "still at the dialog");
        now.prompt_open = None;
        put_session(&sc.1, &now);
        assert!(r.release(&id).unwrap().contains("sent to a:1.1"));
        assert_eq!(sent.lock().unwrap()[0], ("%1".into(), "yes".into(), true));
        assert_eq!(delivery::read(&sc.1, &id).unwrap().state, State::Delivered);
        assert_eq!(r.release(&id), None, "sent once only");
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    /// kiro takes text typed while it works into the running turn: hold it until idle, and
    /// never send C-u, which kiro is not known to take as "clear the line".
    #[test]
    fn a_busy_kiro_session_holds_the_answer_until_idle() {
        let (r, sent, sc) = stored_router("route-kiro");
        let tr = FakeFrontend::default();
        let mut s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "working"));
        s.agent = "kiro".into();
        put_session(&sc.1, &s);
        let o = r
            .deliver(
                &tr,
                &req("ctx-1", "go", None),
                &plan(&["/wt/a"], "/ws", &[s.clone()]),
            )
            .unwrap();
        assert!(sent.lock().unwrap().is_empty());
        assert!(matches!(o, Outcome::Delivered { ref summary } if summary.starts_with("held:")));
        let id = delivery::all(&sc.1)[0].id.clone();
        assert_eq!(r.release(&id), None, "still working");
        s.status = "idle".into();
        put_session(&sc.1, &s);
        assert!(r.release(&id).unwrap().contains("sent to a:1.1"));
        assert_eq!(sent.lock().unwrap()[0], ("%1".into(), "go".into(), false));
    }

    /// A reply held at a dialog whose question was then answered in the pane is not typed: the
    /// session would take it as a new prompt.
    #[test]
    fn a_held_reply_to_a_question_answered_in_the_pane_is_dropped() {
        let (r, sent, sc) = stored_router("route-answered");
        let tr = FakeFrontend::default();
        let mut s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        s.leaf = Some("ctx-1".into());
        s.prompt_open = Some("AskUserQuestion".into());
        s.prompt = Some(crate::model::Prompt {
            text: "Which?".into(),
            at: "2026-12-04T10:00:00Z".into(),
            ..Default::default()
        });
        put_session(&sc.1, &s);
        let none = |_: &str, _: &str| vec![];
        assert!(crate::prompts::pose_open(&sc.1, std::slice::from_ref(&s), &none).unwrap());
        let did = crate::prompts::all(&sc.1)[0].id.clone();
        let mut q = req("ctx-1", "b", None);
        q.reply = Some(Reply {
            decision: did,
            ask: false,
        });
        r.deliver(&tr, &q, &plan(&["/wt/a"], "/ws", &[s.clone()]))
            .unwrap();
        let id = delivery::all(&sc.1)[0].id.clone();
        assert_eq!(delivery::read(&sc.1, &id).unwrap().state, State::Held);
        // The pane's answer is recorded on the mirror, and the dialog closes.
        let m = crate::prompts::all(&sc.1).remove(0);
        let mut m2 = m.clone();
        m2.answer = Some("a".into());
        crate::prompts::tests::put(&sc.1, &m2);
        s.prompt_open = None;
        put_session(&sc.1, &s);
        assert!(r.release(&id).unwrap().contains("answered in the session"));
        assert_eq!(delivery::read(&sc.1, &id).unwrap().state, State::NoteOnly);
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn typing_rules_by_agent() {
        let mut s = sess("/wt/a", "a:1.1", Some(11), "working");
        for (agent, waits) in [
            ("claude-code", false),
            ("", false),
            ("kiro", true),
            ("x", true),
        ] {
            s.agent = agent.into();
            assert_eq!(must_wait(&s).is_some(), waits, "{agent}");
            assert_eq!(typing(agent).clear_first, !waits, "{agent}");
        }
        s.status = "idle".into();
        assert!(must_wait(&s).is_none(), "an idle kiro session takes it now");
        s.prompt_open = Some("permission".into());
        assert!(must_wait(&s).is_some(), "a dialog holds it for every agent");
    }

    #[test]
    fn a_held_answer_whose_session_ends_becomes_note_only() {
        let (r, sent, sc) = stored_router("route-held-gone");
        let tr = FakeFrontend::default();
        let mut s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        s.prompt_open = Some("permission".into());
        put_session(&sc.1, &s);
        r.deliver(
            &tr,
            &req("ctx-1", "y", None),
            &plan(&["/wt/a"], "/ws", &[s]),
        )
        .unwrap();
        let id = delivery::all(&sc.1)[0].id.clone();
        let _ = std::fs::remove_file(sc.1.root.join("fresh/s-a.json"));
        assert!(r.release(&id).unwrap().contains("session ended"));
        assert_eq!(delivery::read(&sc.1, &id).unwrap().state, State::NoteOnly);
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn resend_types_again_without_a_second_note() {
        let (r, sent, sc) = stored_router("route-resend");
        let tr = FakeFrontend::default();
        let s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        put_session(&sc.1, &s);
        let route = plan(&["/wt/a"], "/ws", &[s]);
        r.deliver(&tr, &req("ctx-1", "go", None), &route).unwrap();
        let first = delivery::all(&sc.1)[0].id.clone();
        let mut again = req("ctx-1", "go", None);
        again.resend_of = Some(first.clone());
        r.deliver(&tr, &again, &route).unwrap();
        assert_eq!(sent.lock().unwrap().len(), 2);
        assert_eq!(tr.notes.lock().unwrap().len(), 1);
        let all = delivery::all(&sc.1);
        let new = all.iter().find(|d| d.id != first).unwrap();
        assert_eq!(new.resend_of.as_deref(), Some(first.as_str()));
        let old = delivery::read(&sc.1, &first).unwrap();
        assert_eq!(old.superseded_by.as_deref(), Some(new.id.as_str()));
    }

    #[test]
    fn plans() {
        let s = vec![
            sess("/ws", "o:1.2", Some(21), "idle"),
            sess("/wt/a", "a:1.1", Some(11), "idle"),
        ];
        assert_eq!(
            plan(&["/wt/a"], "/ws", &s),
            Route::Session(Box::new(s[1].clone()))
        );
        assert!(matches!(
            plan(&["/wt/b"], "/ws", &s),
            Route::Orchestrator(_)
        ));
        assert!(matches!(plan(&["/wt/b"], "/x", &s), Route::NoteOnly { .. }));
    }

    #[test]
    fn session_route_sends_and_notes() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let s = [sess("/wt/a", "a:1.1", Some(11), "idle")];
        let route = plan(&["/wt/a"], "/ws", &s);
        let o = r
            .deliver(&tr, &req("ctx-1", "yes\nplease", None), &route)
            .unwrap();
        assert!(matches!(o, Outcome::Delivered { .. }));
        assert_eq!(
            sent.lock().unwrap()[0],
            ("%1".into(), "yes please".into(), true)
        );
        let notes = tr.notes.lock().unwrap();
        assert_eq!(notes[0].0, "ctx-1");
        assert!(notes[0].1.starts_with("ANSWER (fermata, "));
        assert!(notes[0].1.ends_with("): yes please"));
    }

    /// A worker launched in %3 whose agent hasn't started (seconds ago, or long ago).
    pub fn launch(leaf: &str, ago_secs: i64) -> Launch {
        let at = chrono::Utc::now() - chrono::Duration::seconds(ago_secs);
        Launch {
            context: "c".into(),
            role: "worker".into(),
            leaf: Some(leaf.into()),
            agent: "claude-code".into(),
            launch_dir: "/wt/b".into(),
            pane_id: Some("%3".into()),
            tmux_target: Some("b:1.3".into()),
            pid: Some(31),
            launched_at: at.to_rfc3339(),
            ..Default::default()
        }
    }

    /// `std_table()` plus %3, an agent sitting at its trust prompt in /wt/b.
    fn launch_router() -> (Router, Sent) {
        let mut t = std_table();
        t.panes.push(pane("%3", 30, "b:1.3", "claude", "/wt/b"));
        t.ppid.extend([(31, 30), (30, 1)]);
        router_with(t)
    }

    fn home() -> Session {
        let mut h = sess("/ws", "o:1.2", Some(21), "idle");
        h.session_id = "s-home".into();
        h
    }

    #[test]
    fn a_launch_routes_ahead_of_the_orchestrator_but_never_ahead_of_a_live_session() {
        let l = launch("b-1", 200);
        let plan_b = |s: &[Session], ls: &[Launch]| plan_task(("c", "b-1"), &[], "/ws", s, ls);
        let r = plan_b(&[home()], std::slice::from_ref(&l));
        assert!(
            matches!(&r, Route::NotStarted { launch, home: Some(h) } if launch.leaf.as_deref() == Some("b-1") && h.session_id == "s-home"),
            "{r:?}"
        );
        assert!(r.session().is_none(), "nothing to type into without a yes");
        // Its own session started (the launch record not yet removed): the session wins.
        let mut own = sess("/wt/b", "b:1.3", Some(31), "idle");
        own.context = "c".into();
        own.leaf = Some("b-1".into());
        own.tmux_pane_id = Some("%3".into());
        let r = plan_b(&[home(), own.clone()], std::slice::from_ref(&l));
        assert!(matches!(r, Route::Session(s) if s.leaf.as_deref() == Some("b-1")));
        // A home launch, or another task's, is never this task's route.
        let mut h = l.clone();
        (h.role, h.leaf) = ("home".into(), None);
        let other = launch("b-2", 200);
        assert!(matches!(
            plan_b(&[home()], &[h, other]),
            Route::Orchestrator(_)
        ));
    }

    /// The bug this guards: three relaunched workers sat at the trust prompt, and a question
    /// typed for one went to the home session, logged as delivered.
    #[test]
    fn a_task_whose_agent_has_not_started_asks_instead_of_going_home() {
        let (r, sent) = launch_router();
        let tr = FakeFrontend::default();
        for ago in [10, 200] {
            let route = plan_task(("c", "b-1"), &[], "/ws", &[home()], &[launch("b-1", ago)]);
            let o = r.deliver(&tr, &req("b-1", "which?", None), &route).unwrap();
            let Outcome::NotStarted(ns) = o else {
                panic!("{o:?}")
            };
            let state = if ago < 90 {
                LaunchState::Starting
            } else {
                LaunchState::NotStarted
            };
            assert_eq!(ns.state, state);
            assert_eq!(ns.pane_id.as_deref(), Some("%3"));
            assert_eq!(ns.home.as_ref().map(|h| h.0.as_str()), Some("s-home"));
            assert!(
                ns.prompt().contains("session not started")
                    && ns
                        .prompt()
                        .contains("open the pane, or send to the home session (o:1.2)?"),
                "{}",
                ns.prompt()
            );
        }
        assert!(sent.lock().unwrap().is_empty(), "nothing typed anywhere");
        assert!(
            tr.notes.lock().unwrap().is_empty(),
            "nothing noted before a yes"
        );
    }

    #[test]
    fn a_yes_sends_it_home_never_into_the_launching_pane() {
        let (r, sent) = launch_router();
        let tr = FakeFrontend::default();
        let route = plan_task(("c", "b-1"), &[], "/ws", &[home()], &[launch("b-1", 200)]);
        let Outcome::NotStarted(ns) = r.deliver(&tr, &req("b-1", "go", None), &route).unwrap()
        else {
            panic!()
        };
        // A yes to something else (here, the launch while it was starting) asks again.
        let mut stale = (*ns).clone();
        stale.state = LaunchState::Starting;
        let mut yes = req("b-1", "go", None);
        yes.to_home = Some(stale);
        assert!(matches!(
            r.deliver(&tr, &yes, &route).unwrap(),
            Outcome::NotStarted(_)
        ));
        assert!(sent.lock().unwrap().is_empty());
        yes.to_home = Some(*ns);
        let o = r.deliver(&tr, &yes, &route).unwrap();
        let Outcome::Delivered { summary } = o else {
            panic!("{o:?}")
        };
        assert!(
            summary.starts_with("session not started; to the home session instead; sent to o:1.2"),
            "{summary}"
        );
        let typed = sent.lock().unwrap().clone();
        assert_eq!(typed, vec![("%2".into(), "[fermata b-1] go".into(), true)]);
        assert_eq!(tr.notes.lock().unwrap().len(), 1);
    }

    #[test]
    fn with_no_home_session_a_yes_keeps_a_note_only() {
        let (r, sent) = launch_router();
        let tr = FakeFrontend::default();
        let mut gone = launch("b-1", 5);
        gone.pid_dead = true;
        let route = plan_task(("c", "b-1"), &[], "/ws", &[], &[gone]);
        let Outcome::NotStarted(ns) = r.deliver(&tr, &req("b-1", "go", None), &route).unwrap()
        else {
            panic!()
        };
        assert_eq!(ns.state, LaunchState::Failed);
        assert!(
            ns.prompt()
                .ends_with("keep it as a note only (no home session)?")
        );
        let mut yes = req("b-1", "go", None);
        yes.to_home = Some(*ns);
        let o = r.deliver(&tr, &yes, &route).unwrap();
        assert!(
            matches!(&o, Outcome::Delivered { summary } if summary.starts_with("session not started and no home session; note only")),
            "{o:?}"
        );
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(tr.notes.lock().unwrap().len(), 1);
    }

    #[test]
    fn going_to_the_orchestrator_says_so() {
        let (r, _) = router();
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(21), "idle")]);
        let o = r.deliver(&tr, &req("ctx-2", "go", None), &route).unwrap();
        assert!(
            matches!(&o, Outcome::Delivered { summary } if summary.starts_with("no session of its own; to the orchestrator; sent to o:1.2")),
            "{o:?}"
        );
    }

    #[test]
    fn orchestrator_prefix() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(21), "idle")]);
        r.deliver(&tr, &req("ctx-2", "go", None), &route).unwrap();
        assert_eq!(sent.lock().unwrap()[0].1, "[fermata ctx-2] go");
    }

    /// The bug this guards: the orchestrator was recorded at o:1.2, a new pane took that index,
    /// and the answer was typed into a plain zsh.
    #[test]
    fn moved_orchestrator_gets_the_answer_not_the_pane_at_its_old_address() {
        let (r, sent) = router_with(table(
            vec![
                pane("%9", 90, "o:1.2", "zsh", "/other"),
                pane("%2", 20, "o:1.3", "claude", "/ws"),
            ],
            &[(21, 20), (20, 1), (90, 1)],
        ));
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(21), "idle")]);
        let o = r.deliver(&tr, &req("ctx-2", "1", None), &route).unwrap();
        assert_eq!(sent.lock().unwrap()[0].0, "%2");
        assert!(
            matches!(o, Outcome::Delivered { ref summary } if summary.contains("o:1.3 (moved)")),
            "{o:?}"
        );
    }

    #[test]
    fn busy_claude_pane_is_not_asked_about() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(21), "working")]);
        let o = r.deliver(&tr, &req("ctx-3", "go", None), &route).unwrap();
        assert!(matches!(o, Outcome::Delivered { .. }));
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn busy_non_claude_pane_needs_confirm_and_is_not_cleared() {
        // Dead claude pid; the recorded pane is a shell in the worktree, so the fallback applies.
        let (r, sent) = router_with(table(
            vec![pane("%4", 40, "o:1.2", "python3", "/ws")],
            &[(40, 1)],
        ));
        let tr = FakeFrontend::default();
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.2", Some(999), "working")]);
        let o = r.deliver(&tr, &req("ctx-3", "go", None), &route).unwrap();
        let ask = asked(o);
        assert_eq!((&*ask.pane_id, &*ask.status), ("%4", "working"));
        assert!(sent.lock().unwrap().is_empty());
        assert!(tr.notes.lock().unwrap().is_empty());
        let other = Ask {
            pane_id: "%5".into(),
            ..ask.clone()
        };
        let o = r.deliver(&tr, &req("ctx-3", "go", Some(other)), &route);
        assert_eq!(asked(o.unwrap()), ask, "a yes to another pane");
        assert!(sent.lock().unwrap().is_empty());
        r.deliver(&tr, &req("ctx-3", "go", Some(ask)), &route)
            .unwrap();
        assert_eq!(
            sent.lock().unwrap()[0],
            ("%4".into(), "[fermata ctx-3] go".into(), false)
        );
    }

    #[test]
    fn note_only_and_missing_pane() {
        let (r, sent) = router();
        let tr = FakeFrontend::default();
        let o = r
            .deliver(&tr, &req("ctx-4", "x", None), &plan(&[], "/ws", &[]))
            .unwrap();
        assert!(
            matches!(o, Outcome::Delivered { ref summary } if summary.contains("no orchestrator"))
        );
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(tr.notes.lock().unwrap().len(), 1);
        // Dead pid, and the pane at the recorded address is somewhere else: note only.
        let route = plan(&[], "/ws", &[sess("/ws", "o:1.3", Some(999), "idle")]);
        let o = r.deliver(&tr, &req("ctx-4", "x", None), &route).unwrap();
        assert!(matches!(o, Outcome::Delivered { ref summary } if summary.contains("not found")));
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(tr.notes.lock().unwrap().len(), 2);
    }

    #[test]
    fn quick_reply_uses_the_pane_id() {
        let (r, sent) = router();
        let s = sess("/wt/a", "a:1.1", Some(11), "working");
        r.send_to_pane(&s, "ok", None).unwrap();
        assert_eq!(sent.lock().unwrap()[0].0, "%1");
        assert_eq!(r.resolve(&s).unwrap().id, "%1");
        let gone = sess("/wt/z", "z:1.1", None, "idle");
        assert!(r.send_to_pane(&gone, "ok", None).is_err());
        assert!(r.resolve(&gone).is_err());
    }

    /// A shell at its prompt would run the text, however idle its session looks.
    #[test]
    fn a_pane_that_is_not_claude_is_never_typed_into_unasked() {
        for status in ["idle", "waiting", ""] {
            let (r, sent) = router();
            let s = sess("/other", "o:1.3", None, status);
            let ask = asked(r.send_to_pane(&s, "rm x", None).unwrap());
            assert_eq!((&*ask.pane_id, &*ask.status), ("%9", "running zsh"));
            let tr = FakeFrontend::default();
            let route = Route::Orchestrator(Box::new(s.clone()));
            asked(r.deliver(&tr, &req("ctx-1", "go", None), &route).unwrap());
            assert!(sent.lock().unwrap().is_empty());
            assert!(tr.notes.lock().unwrap().is_empty());
            r.send_to_pane(&s, "rm x", Some(&ask)).unwrap();
            assert_eq!(sent.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn a_reply_to_an_open_dialog_asks() {
        let (r, sent, sc) = stored_router("route-dialog");
        let s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        let mut now = s.clone();
        now.prompt_open = Some("AskUserQuestion".into());
        put_session(&sc.1, &now);
        let ask = asked(r.send_to_pane(&s, "1", None).unwrap());
        assert_eq!(ask.status, "at an AskUserQuestion prompt");
        assert!(sent.lock().unwrap().is_empty());
        r.send_to_pane(&s, "1", Some(&ask)).unwrap();
        assert_eq!(sent.lock().unwrap().len(), 1);
        // A yes to one dialog is none to the next.
        now.prompt_open = Some("ExitPlanMode".into());
        put_session(&sc.1, &now);
        asked(r.send_to_pane(&s, "1", Some(&ask)).unwrap());
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_held_answer_is_not_sent_to_what_replaced_claude() {
        let (mut r, sent, sc) = stored_router("route-replaced");
        let tr = FakeFrontend::default();
        let mut s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        s.prompt_open = Some("AskUserQuestion".into());
        put_session(&sc.1, &s);
        let route = plan(&["/wt/a"], "/ws", &[s.clone()]);
        r.deliver(&tr, &req("ctx-1", "rm x", None), &route).unwrap();
        let id = delivery::all(&sc.1)[0].id.clone();
        s.prompt_open = None;
        put_session(&sc.1, &s);
        r.tmux = Box::new(FakeTmux {
            table: table(vec![pane("%1", 40, "a:1.1", "zsh", "/wt/a")], &[(40, 1)]),
            ..Default::default()
        });
        assert!(r.release(&id).unwrap().contains("no longer runs"));
        let d = delivery::read(&sc.1, &id).unwrap();
        assert_eq!(d.state, State::NoteOnly);
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(r.release(&id), None);
    }

    /// Two resends of one delivery: the second is refused before it types.
    #[test]
    fn a_delivery_is_resent_once_and_not_once_received() {
        let (r, sent, sc) = stored_router("route-claim");
        let tr = FakeFrontend::default();
        let s = ids("s-a", sess("/wt/a", "a:1.1", Some(11), "idle"));
        put_session(&sc.1, &s);
        let route = plan(&["/wt/a"], "/ws", &[s]);
        r.deliver(&tr, &req("ctx-1", "go", None), &route).unwrap();
        let id = delivery::all(&sc.1)[0].id.clone();
        let mut again = req("ctx-1", "go", None);
        again.resend_of = Some(id.clone());
        delivery::update(&sc.1, &id, |d| {
            d.received_at = Some("2026-01-01T00:00:00Z".into());
            true
        })
        .unwrap();
        assert!(r.deliver(&tr, &again, &route).is_err());
        assert_eq!(sent.lock().unwrap().len(), 1);
        delivery::update(&sc.1, &id, |d| {
            d.received_at = None;
            true
        })
        .unwrap();
        r.deliver(&tr, &again, &route).unwrap();
        assert!(r.deliver(&tr, &again, &route).is_err());
        assert_eq!(sent.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_final_semicolon_is_escaped() {
        for (text, want) in [
            ("a;", "a\\;"),
            (";", "\\;"),
            ("a;;", "a;\\;"),
            ("a; b", "a; b"),
            ("", ""),
        ] {
            assert_eq!(literal(text), want);
        }
    }

    #[test]
    fn dry_run_touches_nothing() {
        let r = Router::new(true);
        let tr = FakeFrontend::default();
        let route = plan(&["/wt"], "/ws", &[sess("/wt", "real:1.1", None, "idle")]);
        r.deliver(&tr, &req("ctx-5", "x", None), &route).unwrap();
        assert!(tr.notes.lock().unwrap().is_empty());
    }

    /// Real tmux against a scratch session this test creates and kills. Run with `--ignored`.
    /// The pane runs `sh -c 'cat'`, so the "claude" pid is cat and the pane pid its parent.
    #[test]
    #[ignore]
    fn scratch_tmux_roundtrip() {
        let name = format!("fermata-scratch-{}", std::process::id());
        let dir = std::env::temp_dir();
        let dir = dir.to_string_lossy().trim_end_matches('/').to_string();
        tmux(&[
            "new-session",
            "-d",
            "-s",
            &name,
            "-c",
            &dir,
            "-x",
            "120",
            "-y",
            "20",
            "sh -c 'cat; :'",
        ])
        .unwrap();
        // A second pane before the first shifts nothing by pid, but would by address.
        tmux(&[
            "split-window",
            "-b",
            "-t",
            &format!("={name}:"),
            "-c",
            &dir,
            "sleep 30",
        ])
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let t = panes::real_table(Duration::ZERO).unwrap();
        let shell = t
            .panes
            .iter()
            .find(|p| p.addr.starts_with(&format!("{name}:")) && p.command != "sleep")
            .expect("scratch pane")
            .clone();
        let cat = t
            .ppid
            .iter()
            .find(|(_, pp)| **pp == shell.pid)
            .map(|(c, _)| *c)
            .expect("cat under the pane shell");
        let s = Session {
            claude_pid: Some(cat),
            tmux_target: Some(format!("{name}:0.0")),
            worktree: dir.clone(),
            status: "idle".into(),
            ..Default::default()
        };
        let r = Router {
            tmux: Box::new(RealTmux),
            dry_run: false,
            store: None,
            fresh: Box::new(|_, _| None),
        };
        let resolved = r.resolve(&s);
        let destroy = panes::resolve(&t, &s, Use::Destroy);
        let tr = FakeFrontend::default();
        let o = r.deliver(
            &tr,
            &req("ctx-x", "hello $HOME; Enter", None),
            &Route::Orchestrator(Box::new(s)),
        );
        let semi =
            [";", "semi;", "two;;", "back\\;"].map(|t| RealTmux.send_text(&shell.id, t, false));
        let dash = RealTmux.send_text(&shell.id, "-R dash", false);
        std::thread::sleep(Duration::from_millis(300));
        let pane = tmux(&["capture-pane", "-p", "-t", &shell.id]).unwrap_or_default();
        let _ = tmux(&["kill-session", "-t", &format!("={name}")]);
        let resolved = resolved.unwrap();
        assert_eq!(resolved.id, shell.id);
        assert!(resolved.by_pid);
        assert_eq!(destroy.unwrap().id, shell.id);
        assert!(
            matches!(o.unwrap(), Outcome::Delivered { ref summary } if summary.starts_with("sent")),
        );
        assert!(
            pane.contains("[fermata ctx-x] hello $HOME; Enter"),
            "pane: {pane}"
        );
        dash.unwrap();
        for (s, want) in semi
            .into_iter()
            .zip(["\n;\n", "\nsemi;\n", "\ntwo;;\n", "\nback\\;\n"])
        {
            s.unwrap();
            assert!(pane.contains(want), "{want:?} in pane: {pane}");
        }
        assert!(pane.contains("-R dash"), "pane: {pane}");
        assert_eq!(tr.notes.lock().unwrap().len(), 1);
    }
}
