//! `baton-hook <agent> event`: what a session is doing, written to the state directory
//! (baton/references/state.md). This is fermata's `hook.rs` session handling moved into baton,
//! on neutral events, so every agent writes one format. It never blocks. It prints nothing except
//! on a person's prompt to a worker whose task has unresolved decisions: then it reminds the
//! session to record and close the ones the prompt answers ([`decisions_note`]).
//!
//! At a turn end it also records, through `tracker.sh ask`, a question the session asked in baton's
//! format and did not record itself ([`unrecorded`]).
//!
//! The session file gets every change; the task file (for a worker) gets the hook-owned fields
//! and `last_activity`; only the event kinds in the contract become log lines.

use crate::agent::{Agent, Decoded, Ev};
use crate::who::Who;
use crate::{Hook, Outcome, asks, who};
use baton_state::model::Body;
use baton_state::{Event, Session, Store, Tmux, Waiting, read};
use serde_json::Value;
use std::io;
use std::path::PathBuf;

pub fn run(hook: &Hook) -> Outcome {
    let Some(mut d) = hook.agent.decode(&hook.payload) else {
        return Outcome::Allow;
    };
    let who = match who::cached(&d.session_id) {
        Some(w) if !matches!(d.ev, Ev::SessionStart { .. }) => w,
        _ => {
            let w = who::resolve(hook.agent, &hook.baton, &hook.payload);
            who::remember(&d.session_id, w.as_ref());
            w
        }
    };
    if let Some(who) = who
        && let Ok(store) = Store::open(&who.context)
    {
        if let Ev::Stop { message } = &mut d.ev
            && message.is_empty()
            && let Some(said) = hook.agent.logged_reply(&d.session_id)
        {
            *message = said;
        }
        let _ = apply(&store, hook.agent, &who, &d, &RealProbe);
        if let Ev::Stop { message } = &d.ev
            && d.subagent.is_none()
        {
            record_asks(&hook.baton, &store, &who, &d.session_id, message);
        }
        if matches!(
            d.ev,
            Ev::SessionStart { .. } | Ev::Prompt { .. } | Ev::Stop { .. }
        ) {
            refresh_if_stale(&hook.baton, &store, &who);
        }
        if let Ev::Prompt { text } = &d.ev
            && let Some(note) = decisions_note(&store, &who, text)
        {
            return hook.agent.prompt_context(&note);
        }
    }
    Outcome::Allow
}

/// Record the questions a turn ended with and nobody recorded: start `tracker.sh ask` for them,
/// detached, so the hook returns at once. What it did, and why it could not, is in `asks.log`.
fn record_asks(baton: &std::path::Path, store: &Store, who: &Who, sid: &str, message: &str) {
    let Ok(session) = read::snapshot::<Session>(&store.session_path(sid)) else {
        return;
    };
    let since = session.turn_started_at.unwrap_or(session.started_at);
    let asks = unrecorded(store, who, message, &since);
    if asks.is_empty() {
        return;
    }
    let (Some(script), Some(dir)) = (
        crate::proc::script(baton, "tracker.sh"),
        baton_state::paths::contexts_root().and_then(|r| Some(r.parent()?.join("hook"))),
    ) else {
        return;
    };
    let log = dir.join("asks.log");
    let long = std::fs::metadata(&log).is_ok_and(|m| m.len() > ASKS_LOG_MAX);
    let out = std::fs::create_dir_all(&dir).and_then(|_| {
        let mut o = std::fs::OpenOptions::new();
        o.create(true).write(true);
        if long {
            o.truncate(true)
        } else {
            o.append(true)
        };
        o.open(&log)
    });
    let Ok(out) = out else { return };
    let mut cmd = std::process::Command::new("bash");
    cmd.arg("-c")
        .arg(ask_script(&script.to_string_lossy(), &asks, &since))
        .env("BATON_CONTEXT", &who.context)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(out);
    if std::path::Path::new(&who.launch_dir).is_dir() {
        cmd.current_dir(&who.launch_dir);
    }
    // Its own process group: the agent may stop the hook's when the hook returns.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    if cmd.spawn().is_ok() && who.role == "worker" {
        // The state is being declared for this turn, so a reader must not say it wasn't.
        let _ = store.update_session(sid, false, |s| {
            if s.status == "idle" {
                s.declared_state = Some("current".into());
            }
        });
    }
}

const ASKS_LOG_MAX: u64 = 256 * 1024;

/// Who the hook records a question as: not `session`, which is a frontend's copy of a dialog.
const ASKED_BY: &str = "turn-end";

/// The questions in `message` that its turn (from `since`) left unrecorded, each with its task: a
/// worker's own, and in a home session the one whose `### <task-id>` section asks. A task with any
/// decision asked in the turn is the session's own doing and is left alone.
fn unrecorded(store: &Store, who: &Who, message: &str, since: &str) -> Vec<asks::Ask> {
    let home = who.role == "home";
    if !home && who.leaf.is_none() {
        return vec![];
    }
    let since = baton_state::parse_time(since);
    let recorded = |leaf: &str| {
        let task = read::snapshot::<baton_state::Task>(&store.task_path(leaf)).ok();
        task.and_then(|t| t.decisions).is_some_and(|d| {
            d.items.iter().any(|d| {
                let at = d.asked_at.as_deref().and_then(baton_state::parse_time);
                at.zip(since).is_some_and(|(a, s)| a >= s)
            })
        })
    };
    let mut out = asks::parse(message, home);
    if !home {
        for a in &mut out {
            a.leaf = who.leaf.clone();
        }
    }
    out.retain(|a| a.leaf.as_deref().is_some_and(|l| !recorded(l)));
    out
}

/// One `tracker.sh ask` per question, in order. A session sometimes leaves its own `decide` running
/// in the background as the turn ends, so this waits a moment; `ask` then looks for it again.
fn ask_script(tracker: &str, asks: &[asks::Ask], since: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\0', "").replace('\'', r"'\''"));
    let mut sh = String::from("sleep \"${BATON_ASK_SETTLE:-5}\"\n");
    for a in asks {
        sh += &format!(
            "bash {} ask {} --question {}",
            q(tracker),
            q(a.leaf.as_deref().unwrap_or_default()),
            q(&a.question)
        );
        for o in &a.options {
            sh += &format!(" --option {}", q(o));
        }
        if let Some(n) = a.rec {
            sh += &format!(" --rec {n}");
        }
        sh += &format!(" --by {ASKED_BY} --unless-asked-since {}\n", q(since));
    }
    sh
}

/// How many unresolved decisions the prompt-time reminder lists by name.
const NOTE_LISTS: usize = 5;

/// The reminder given with a person's prompt to a worker session whose task has unresolved
/// decisions, or `None`. A decision closes only through `tracker.sh resolve`; a user who answers
/// in the pane, or a session that moves on and asks a newer question, otherwise leaves it open for
/// good, and every reader counts it as waiting on the user (baton/references/asking-questions.md,
/// "Answered in the pane"). The prompt is the moment the answer arrives, so the reminder is given
/// then, with the ids the session needs. Read from the task file, which `tracker.sh` writes
/// through on every decision verb, so a session's own `decide` and `resolve` show at once.
pub fn decisions_note(store: &Store, who: &Who, prompt: &str) -> Option<String> {
    if who.role != "worker" || injected(prompt) {
        return None;
    }
    let leaf = who.leaf.as_deref()?;
    let task: baton_state::Task = read::snapshot(&store.task_path(leaf)).ok()?;
    let open: Vec<_> = task
        .decisions?
        .items
        .into_iter()
        .filter(|d| d.status != "resolved")
        .collect();
    if open.is_empty() {
        return None;
    }
    let mut lines = vec![format!(
        "baton: {leaf} has {} unresolved decision(s) in the tracker:",
        open.len()
    )];
    for d in open.iter().take(NOTE_LISTS) {
        let q = gist(&d.question, 100);
        lines.push(format!("- {} ({}): {q}", d.id, d.status));
    }
    if open.len() > NOTE_LISTS {
        lines.push(format!(
            "- and {} more (tracker.sh decisions {leaf})",
            open.len() - NOTE_LISTS
        ));
    }
    lines.push(format!(
        "If this message answers one, record it unless it came framed `[fermata {leaf} <id> answer]` \
         (`tracker.sh reply {leaf} <id> --kind answer --by user --text \"…\"`), and once you have \
         acted on it, `tracker.sh resolve {leaf} <id> --outcome \"…\"`. When a newer question \
         replaces one, pose it with `decide … --supersedes <id>`; one that no longer matters, \
         resolve with an outcome that says why."
    ));
    Some(lines.join("\n"))
}

/// `text` on one line, cut to `max` characters with an ellipsis.
fn gist(text: &str, max: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        return one;
    }
    let cut: String = one.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// How old the context's tracker parts may get before a session's hook asks for a refresh.
const REFRESH_AFTER_SECS: i64 = 15 * 60;
/// How often the hooks of one context may ask, whatever came of the last ask.
const ASK_EVERY_SECS: i64 = 5 * 60;

/// Start `scripts/state.sh refresh` detached when `context.json`'s tracker parts are older than
/// [`REFRESH_AFTER_SECS`] (or were never read), at most once per [`ASK_EVERY_SECS`] per context.
/// This is how a machine that never pulls, or a long session, still sees other machines' writes.
/// Never waits on it: the hook returns as soon as the script has detached.
fn refresh_if_stale(baton: &std::path::Path, store: &Store, who: &Who) {
    if std::env::var("BATON_STATE_REFRESH").as_deref() == Ok("off") {
        return;
    }
    let now = chrono::Utc::now();
    let observed = read::snapshot::<baton_state::Summary>(&store.summary_path())
        .ok()
        .and_then(|s| s.tasks)
        .and_then(|t| baton_state::parse_time(&t.observed_at));
    let mark = store.dir().join(".refresh.asked");
    let asked = std::fs::metadata(&mark)
        .and_then(|m| m.modified())
        .ok()
        .map(chrono::DateTime::<chrono::Utc>::from);
    if !refresh_due(observed, asked, now) {
        return;
    }
    let Some(script) = crate::proc::script(baton, "state.sh") else {
        return;
    };
    if std::fs::write(&mark, b"").is_err() {
        return;
    }
    let mut cmd = std::process::Command::new("bash");
    cmd.arg(script)
        .args(["refresh", "--background", "--if-older"])
        .arg(REFRESH_AFTER_SECS.to_string())
        .env("BATON_CONTEXT", &who.context)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if std::path::Path::new(&who.launch_dir).is_dir() {
        cmd.current_dir(&who.launch_dir);
    }
    let _ = cmd.spawn();
}

/// Whether to ask: the tracker parts are stale (or unread), and no hook asked lately.
fn refresh_due(
    observed: Option<chrono::DateTime<chrono::Utc>>,
    asked: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    let stale = observed.is_none_or(|t| (now - t).num_seconds() >= REFRESH_AFTER_SECS);
    let quiet = asked.is_none_or(|t| (now - t).num_seconds() >= ASK_EVERY_SECS);
    stale && quiet
}

/// What a hook learns from its environment rather than its payload.
pub trait Probe {
    fn tmux(&self) -> Option<Tmux>;
    fn branch(&self, dir: &str) -> Option<String>;
    /// The agent process that ran this hook.
    fn agent_pid(&self) -> Option<i64>;
    fn alive(&self, pid: i64) -> bool;
    /// Where sub-agent descriptions wait for their `WorkerStart`.
    fn pending_dir(&self) -> Option<PathBuf>;
}

pub struct RealProbe;

impl Probe for RealProbe {
    fn tmux(&self) -> Option<Tmux> {
        std::env::var_os("TMUX")?;
        let pane_id = std::env::var("TMUX_PANE").unwrap_or_default();
        let mut args = vec!["display-message", "-p"];
        if !pane_id.is_empty() {
            args.extend(["-t", &pane_id]);
        }
        args.push("#{session_name}\t#{window_index}\t#{pane_index}\t#{pane_id}");
        let out = crate::proc::run(std::path::Path::new("tmux"), &args, None, None)?;
        let mut it = out.trim_end().split('\t').map(str::to_string);
        Some(Tmux {
            session: it.next()?,
            window: it.next()?,
            pane: it.next()?,
            pane_id: it.next().filter(|p| !p.is_empty()).unwrap_or(pane_id),
            extra: Default::default(),
        })
    }

    fn branch(&self, dir: &str) -> Option<String> {
        crate::proc::git(
            std::path::Path::new(dir),
            &["rev-parse", "--abbrev-ref", "HEAD"],
        )
    }

    fn agent_pid(&self) -> Option<i64> {
        // Agents run hooks through a shell, and the plugin through `hooks/run`, which execs; so
        // skip shells that did not exec, at most three hops.
        let mut pid = std::os::unix::process::parent_id() as i64;
        for _ in 0..3 {
            let out = crate::proc::run(
                std::path::Path::new("ps"),
                &["-o", "ppid=,comm=", "-p", &pid.to_string()],
                None,
                None,
            )?;
            let mut it = out.split_whitespace();
            let (Some(ppid), Some(comm)) = (it.next(), it.next()) else {
                break;
            };
            let name = comm
                .rsplit('/')
                .next()
                .unwrap_or(comm)
                .trim_start_matches('-');
            if !matches!(name, "sh" | "bash" | "zsh" | "dash") {
                break;
            }
            match ppid.parse() {
                Ok(p) if p > 1 => pid = p,
                _ => break,
            }
        }
        Some(pid)
    }

    fn alive(&self, pid: i64) -> bool {
        baton_state::pid_alive(pid)
    }

    fn pending_dir(&self) -> Option<PathBuf> {
        Some(
            baton_state::paths::contexts_root()?
                .parent()?
                .join("hook/workers"),
        )
    }
}

/// Claude Code also submits prompts it injects on an agent's or the system's behalf.
const INJECTED: &[&str] = &[
    "<agent-message",
    "<task-notification",
    "[SYSTEM NOTIFICATION",
];

fn injected(prompt: &str) -> bool {
    let p = prompt.trim_start();
    INJECTED.iter().any(|m| p.starts_with(m))
}

/// Apply one decoded event to the store.
pub fn apply(
    store: &Store,
    agent: Agent,
    who: &Who,
    d: &Decoded,
    probe: &dyn Probe,
) -> io::Result<()> {
    let source = format!("hook:{}", agent.name());
    let now = store.now();
    let sid = d.session_id.as_str();
    let fresh = !store.session_path(sid).exists();
    let mut events: Vec<Body> = Vec::new();
    // (what the task's last_activity says; whether this event is task activity at all)
    let mut activity: Option<String> = None;
    let mut task_edit: Box<dyn FnOnce(&mut baton_state::Task)> = Box::new(|_| {});

    // For an agent whose prompt opens a session (kiro), a prompt to a new session, or to one that
    // ended or whose process is gone (a resume), is the session's start; its later SessionStart
    // then changes nothing.
    let opens = agent.prompt_opens_session();
    let previous: Option<Session> = (!fresh)
        .then(|| read::snapshot(&store.session_path(sid)).ok())
        .flatten();
    let reopened = previous
        .as_ref()
        .is_some_and(|s| s.status == "ended" || s.pid.is_some_and(|p| !probe.alive(p)));
    let opening = opens && matches!(d.ev, Ev::Prompt { .. }) && (fresh || reopened);
    let late_start = opens && matches!(d.ev, Ev::SessionStart { .. }) && !fresh;
    let start = (matches!(d.ev, Ev::SessionStart { .. }) && !late_start) || opening;
    let (tmux, pid, branch): (Option<Tmux>, Option<i64>, Option<String>) = if start || fresh {
        let dir = d.cwd.clone().unwrap_or_else(|| who.launch_dir.clone());
        (probe.tmux(), probe.agent_pid(), probe.branch(&dir))
    } else {
        (None, None, None)
    };
    let seat = (tmux.as_ref().map(|t| t.pane_id.clone()), pid);
    if start {
        retire_seat(store, sid, tmux.as_ref(), pid, probe, &source)?;
    }

    let mut edit_session: Box<dyn FnOnce(&mut Session) + '_> = Box::new(|_| {});
    match &d.ev {
        Ev::SessionStart { .. } if late_start => {
            // kiro: the prompt before it already opened the session and set what it is doing.
        }
        Ev::SessionStart { source: how } => {
            edit_session = Box::new(|s| {
                s.status = "idle".into();
                s.waiting = None;
                s.idle_since = Some(now.clone());
                s.ended_at = None;
            });
            if how != "compact" {
                events.push(Body::SessionStart {
                    role: who.role.clone(),
                    agent: agent.name().into(),
                    resumed: (!how.is_empty()).then(|| how == "resume"),
                });
            }
            activity = Some("session start".into());
        }
        Ev::Prompt { text } => {
            let person = !injected(text);
            let text = text.clone();
            let t2 = text.clone();
            let n = now.clone();
            edit_session = Box::new(move |s| {
                s.status = "working".into();
                s.waiting = None;
                s.idle_since = None;
                s.turn_started_at = Some(n);
                s.declared_state = None;
                if opening {
                    s.ended_at = None;
                }
                if person {
                    s.set_last_prompt(Some(&t2));
                }
            });
            if opening {
                events.push(Body::SessionStart {
                    role: who.role.clone(),
                    agent: agent.name().into(),
                    resumed: reopened.then_some(true),
                });
            }
            if person {
                let t3 = text.clone();
                task_edit = Box::new(move |t| t.set_last_prompt(Some(&t3)));
            }
            events.push(Body::Prompt {
                text,
                from: if person { "person" } else { "agent" }.into(),
            });
            activity = Some(if person { "prompt" } else { "agent message" }.into());
        }
        Ev::PreTool { tool, input, .. } => {
            let dialog = agent.dialog_tool(tool) && d.subagent.is_none();
            let questions = if dialog {
                questions(tool, input)
            } else {
                vec![]
            };
            if agent.worker_tool(tool) {
                pending_push(probe, sid, input);
            }
            let (tool_c, now_c, sub) = (tool.clone(), now.clone(), d.subagent.is_some());
            let first = questions.first().cloned();
            edit_session = Box::new(move |s| {
                s.last_tool = Some(tool_c.clone());
                s.tool_calls += 1;
                if s.status == "ended" || sub {
                    // A sub-agent's call says nothing about whether the session itself is waiting.
                    return;
                }
                if let Some((text, options)) = first {
                    let kind = if tool_c == "AskUserQuestion" {
                        "question"
                    } else {
                        "dialog"
                    };
                    let mut w = Waiting::new(kind, &text, &now_c);
                    w.options = Some(options);
                    w.tool = Some(tool_c);
                    s.waiting = Some(w);
                    s.status = "needs_input".into();
                    s.idle_since = None;
                    return;
                }
                // Calls made side by side with a dialog don't close it.
                if s.waiting
                    .as_ref()
                    .is_some_and(|w| w.kind != "permission" && within(&w.since, &now_c, 2))
                {
                    return;
                }
                s.status = "working".into();
                s.waiting = None;
                s.idle_since = None;
            });
            for (text, options) in questions {
                events.push(Body::Question {
                    text,
                    options,
                    decision: None,
                    tool: Some(tool.clone()),
                });
            }
            let t = tool.clone();
            task_edit = Box::new(move |task| task.last_tool = Some(t));
            activity = Some(format!("tool: {tool}"));
        }
        Ev::Permission { tool, input } => {
            if agent.dialog_tool(tool) {
                return Ok(());
            }
            let (text, resource) = describe(tool, input);
            let (t, n, tool_c) = (text.clone(), now.clone(), tool.clone());
            edit_session = Box::new(move |s| {
                let mut w = Waiting::new("permission", &t, &n);
                w.tool = Some(tool_c);
                s.waiting = Some(w);
                s.status = "needs_permission".into();
                s.idle_since = None;
            });
            events.push(Body::Permission {
                text,
                tool: Some(tool.clone()),
                resource,
            });
            activity = Some(format!("permission: {tool}"));
        }
        Ev::Notification { kind, message } => {
            let Some((status, wait_kind)) = notification_status(kind, message) else {
                return Ok(());
            };
            let text = if message.is_empty() {
                kind.clone()
            } else {
                message.clone()
            };
            let n = now.clone();
            edit_session = Box::new(move |s| {
                if s.status == "ended" {
                    return;
                }
                s.status = status.into();
                if status == "working" {
                    s.idle_since = None;
                    return;
                }
                // A question's or permission's own notification must not replace what it asks.
                if s.waiting.is_none() {
                    s.waiting = Some(Waiting::new(wait_kind, &text, &n));
                }
                s.idle_since.get_or_insert(n);
            });
        }
        Ev::PostTool {
            tool,
            failed,
            response,
            ..
        } => {
            if !agent.dialog_tool(tool) || d.subagent.is_some() {
                return Ok(());
            }
            let failed = *failed;
            let (n, tool_c) = (now.clone(), tool.clone());
            edit_session = Box::new(move |s| {
                if s.waiting
                    .as_ref()
                    .is_some_and(|w| w.tool.as_deref() != Some(&tool_c))
                {
                    return;
                }
                s.waiting = None;
                // A dismissed dialog usually ends the turn, and no Stop follows.
                if failed {
                    s.status = "idle".into();
                    s.idle_since = Some(n);
                } else {
                    s.status = "working".into();
                    s.idle_since = None;
                }
            });
            if !failed {
                for text in answers(tool, response) {
                    events.push(Body::Answer {
                        text,
                        decision: None,
                        from: "person".into(),
                    });
                }
            }
            activity = Some(format!("answered: {tool}"));
        }
        Ev::Stop { message } => {
            if d.subagent.is_some() {
                return Ok(());
            }
            let (m, n) = (message.clone(), now.clone());
            // A worker's task: was its declared state written in this turn? A fact, read from the
            // task file the tracker writes through to, not from the message (`record_asks` reads
            // that, for one fixed format).
            let declared = who.leaf.as_deref().map(|leaf| declared_at(store, leaf));
            edit_session = Box::new(move |s| {
                s.status = "idle".into();
                s.waiting = None;
                s.declared_state = declared.map(|d| {
                    let since = s.turn_started_at.as_deref().unwrap_or(&s.started_at);
                    declared_marker(d.as_deref(), since).to_string()
                });
                s.idle_since = Some(n);
                s.set_last_message(Some(&m));
            });
            let m2 = message.clone();
            task_edit = Box::new(move |t| t.set_last_message(Some(&m2)));
            let (tail, _) = baton_state::text::tail(message);
            events.push(Body::TurnEnd {
                message: tail,
                tool_calls: None,
            });
            activity = Some("turn end".into());
        }
        Ev::WorkerStart { id, agent_type } => {
            let description =
                pending_take(probe, sid, agent_type).unwrap_or_else(|| agent_type.clone());
            events.push(Body::WorkerStart {
                worker_id: id.clone(),
                description,
                agent_type: (!agent_type.is_empty()).then(|| agent_type.clone()),
            });
            activity = Some(format!("worker start: {agent_type}"));
        }
        Ev::WorkerStop {
            id,
            agent_type,
            report,
        } => {
            events.push(Body::WorkerStop {
                worker_id: id.clone(),
                report: (!report.is_empty()).then(|| report.clone()),
            });
            activity = Some(format!("worker stop: {agent_type}"));
        }
        Ev::SessionEnd { reason } => {
            let n = now.clone();
            edit_session = Box::new(move |s| {
                s.status = "ended".into();
                s.ended_at = Some(n);
                s.waiting = None;
            });
            events.push(Body::SessionEnd {
                reason: (!reason.is_empty()).then(|| reason.clone()),
            });
            activity = Some("session end".into());
        }
    }

    // Log lines first: a reader woken by the snapshot change then finds the lines that explain it
    // (an answer, the questions of a dialog). See "Write order" in references/state.md.
    for body in events {
        store.append(&Event::new(
            body,
            &now,
            &source,
            Some(sid),
            who.leaf.as_deref(),
        ))?;
    }

    store.update_session(sid, true, |s| {
        s.agent = agent.name().into();
        s.role = who.role.clone();
        s.leaf = who.leaf.clone();
        s.context = who.context.clone();
        s.launch_dir = who.launch_dir.clone();
        if let Some(c) = &d.cwd {
            s.cwd = c.clone();
        } else if s.cwd.is_empty() {
            s.cwd = who.launch_dir.clone();
        }
        if d.transcript.is_some() {
            s.transcript = d.transcript.clone();
        }
        if start || fresh {
            s.tmux = tmux;
            s.pid = pid.or(s.pid);
            s.branch = branch.or_else(|| who.branch.clone());
        }
        edit_session(s);
    })?;
    if start {
        take_launch(store, who, seat.0.as_deref(), seat.1)?;
    }

    if let Some(leaf) = who.leaf.as_deref()
        && let Some(what) = activity
    {
        store.update_task(leaf, true, |t| {
            if t.agent.is_none() {
                // Created by the hook, before baton:start wrote it (or by the tracker owner, with
                // no local work yet): fill what the worktree says.
                t.agent = Some(agent.name().into());
                t.kind = who.kind.clone();
                t.branch = t.branch.take().or_else(|| who.branch.clone());
                t.worktree = t.worktree.take().or_else(|| who.worktree.clone());
            }
            task_edit(t);
            t.last_activity = baton_state::Activity {
                at: now.clone(),
                what,
                source: source.clone(),
                extra: Default::default(),
            };
        })?;
    }

    if start && who.role == "home" {
        store.prune(|p| probe.alive(p))?;
    }
    Ok(())
}

/// When the task's declared state was set: `None` when none is declared (or the task file can't
/// be read), `Some("")` when one is declared with no readable time.
fn declared_at(store: &Store, leaf: &str) -> Option<String> {
    let task: baton_state::Task = read::snapshot(&store.task_path(leaf)).ok()?;
    let tracker = task.tracker?;
    tracker.declared()?;
    let at = tracker.state.as_ref()?.get("at").and_then(Value::as_str);
    Some(at.unwrap_or_default().to_string())
}

/// `current` when the declared state was set at or after `since` (the turn's start), `stale` when
/// before it (or its time can't be read), `none` when nothing is declared (state.md, sessions).
fn declared_marker(at: Option<&str>, since: &str) -> &'static str {
    let Some(at) = at else { return "none" };
    match (baton_state::parse_time(at), baton_state::parse_time(since)) {
        (Some(a), Some(b)) if a >= b => "current",
        _ => "stale",
    }
}

/// End older sessions in the seat this one now occupies, in every context: the same agent process
/// (`/clear` gives it a new id), or the same tmux pane when the old one's process is gone. A pane
/// whose old process still runs keeps its session: that is a nested agent started from its shell.
fn retire_seat(
    store: &Store,
    sid: &str,
    tmux: Option<&Tmux>,
    pid: Option<i64>,
    probe: &dyn Probe,
    source: &str,
) -> io::Result<()> {
    let root = store.dir().parent().map(PathBuf::from);
    let names = root.as_deref().map(read::contexts).unwrap_or_default();
    let pane = tmux.map(|t| t.pane_id.as_str()).filter(|p| !p.is_empty());
    for name in names {
        let Ok(other) = Store::new(root.as_deref().unwrap(), &name) else {
            continue;
        };
        for (_, s) in other.sessions() {
            let Ok(s) = s else { continue };
            if s.session_id == sid || s.status == "ended" {
                continue;
            }
            let same_pid = pid.is_some() && s.pid == pid;
            let same_pane = pane.is_some()
                && s.tmux.as_ref().map(|t| t.pane_id.as_str()) == pane
                && !s.pid.is_some_and(|p| probe.alive(p));
            if !(same_pid || same_pane) {
                continue;
            }
            let at = other.now();
            other.update_session(&s.session_id, false, |o| {
                o.status = "ended".into();
                o.ended_at = Some(at.clone());
                o.waiting = None;
            })?;
            let ev = Event::new(
                Body::SessionEnd {
                    reason: Some(format!("replaced by {sid}")),
                },
                &at,
                source,
                Some(&s.session_id),
                s.leaf.as_deref(),
            );
            other.append(&ev)?;
        }
    }
    Ok(())
}

/// The session's file is written: remove the launch record it takes over (state.md,
/// "launches/"). Its seat's in every context; else this task's, launched in the same directory.
fn take_launch(store: &Store, who: &Who, pane: Option<&str>, pid: Option<i64>) -> io::Result<()> {
    let root = store.dir().parent().map(PathBuf::from);
    for name in root.as_deref().map(read::contexts).unwrap_or_default() {
        if name != store.context()
            && let Ok(other) = Store::new(root.as_deref().unwrap(), &name)
        {
            other.take_launch(pane, pid, None, "")?;
        }
    }
    store.take_launch(pane, pid, who.leaf.as_deref(), &who.launch_dir)?;
    Ok(())
}

/// Whether `since` is under `secs` seconds before `now`.
fn within(since: &str, now: &str, secs: i64) -> bool {
    match (baton_state::parse_time(since), baton_state::parse_time(now)) {
        (Some(a), Some(b)) => (b - a).num_seconds() < secs,
        _ => false,
    }
}

/// The questions a dialog tool asks: text and option labels.
fn questions(tool: &str, input: &Value) -> Vec<(String, Vec<String>)> {
    if tool != "AskUserQuestion" {
        let plan = input.get("plan").and_then(Value::as_str).unwrap_or("");
        let text = if plan.is_empty() {
            "Approve the plan?"
        } else {
            plan
        };
        return vec![(text.to_string(), vec![])];
    }
    let qs = input
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let out: Vec<_> = qs
        .iter()
        .filter_map(|q| {
            let text = q.get("question").and_then(Value::as_str)?.to_string();
            let options = q
                .get("options")
                .and_then(Value::as_array)
                .map(|o| {
                    o.iter()
                        .filter_map(|o| {
                            o.get("label")
                                .and_then(Value::as_str)
                                .or_else(|| o.as_str())
                        })
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Some((text, options))
        })
        .collect();
    if out.is_empty() {
        vec![("A question".into(), vec![])]
    } else {
        out
    }
}

/// The answers a dialog tool returned.
fn answers(tool: &str, response: &Value) -> Vec<String> {
    if tool != "AskUserQuestion" {
        return vec!["approved".into()];
    }
    if let Some(m) = response.get("answers").and_then(Value::as_object) {
        return m
            .iter()
            .map(|(q, a)| match a.as_str() {
                Some(a) => format!("{q} → {a}"),
                None => format!("{q} → {a}"),
            })
            .collect();
    }
    match response {
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        Value::Null => vec![],
        v => vec![v.to_string()],
    }
}

/// A permission prompt's text, and the resource it is about.
fn describe(tool: &str, input: &Value) -> (String, Option<String>) {
    let get = |k: &str| {
        input
            .get(k)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    };
    if let Some(c) = get("command") {
        return (format!("{tool}: {c}"), None);
    }
    if let Some(r) = get("file_path")
        .or_else(|| get("notebook_path"))
        .or_else(|| get("url"))
        .or_else(|| get("path"))
    {
        return (format!("{tool}: {r}"), Some(r.to_string()));
    }
    let mut j = input.to_string();
    if j.len() > 200 {
        let mut end = 200;
        while !j.is_char_boundary(end) {
            end -= 1;
        }
        j.truncate(end);
        j.push('…');
    }
    (
        if input.is_null() {
            tool.to_string()
        } else {
            format!("{tool}: {j}")
        },
        None,
    )
}

/// A notification's status and, when it opens a wait, the wait's kind. `None` to ignore it.
fn notification_status(kind: &str, message: &str) -> Option<(&'static str, &'static str)> {
    let k: String = kind
        .chars()
        .filter(|c| *c != '_')
        .collect::<String>()
        .to_lowercase();
    match k.as_str() {
        "permissionprompt" => Some(("needs_permission", "permission")),
        "idleprompt" => Some(("needs_input", "question")),
        "elicitationdialog" => Some(("needs_input", "dialog")),
        "authsuccess" => Some(("working", "")),
        _ => {
            const ASKS: &[&str] = &[
                "how should",
                "what would you like",
                "which option",
                "do you want",
                "should i",
                "should we",
                "would you like",
                "please choose",
                "please select",
            ];
            let m = message.to_lowercase();
            ASKS.iter()
                .any(|a| m.contains(a))
                .then_some(("needs_input", "question"))
        }
    }
}

// Sub-agent descriptions travel from the PreToolUse that starts one to its SubagentStart, which
// names only the agent's type. Kept beside the who-markers, outside the contract.

fn pending_path(probe: &dyn Probe, sid: &str) -> Option<PathBuf> {
    let ok = !sid.is_empty()
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| probe.pending_dir().map(|d| d.join(format!("{sid}.json"))))?
}

fn with_pending<T>(
    probe: &dyn Probe,
    sid: &str,
    f: impl FnOnce(&mut Vec<Value>) -> T,
) -> Option<T> {
    let path = pending_path(probe, sid)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .ok()?;
    lock.lock().ok()?;
    let mut list: Vec<Value> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let out = f(&mut list);
    if list.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else {
        let _ = std::fs::write(&path, Value::from(list).to_string());
    }
    Some(out)
}

fn pending_push(probe: &dyn Probe, sid: &str, input: &Value) {
    let desc = input
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let ty = input
        .get("subagent_type")
        .and_then(Value::as_str)
        .unwrap_or("general-purpose")
        .to_string();
    with_pending(probe, sid, |l| {
        l.push(serde_json::json!({"description": desc, "agent_type": ty}));
        // A start that never came must not pair with a later one forever.
        if l.len() > 32 {
            l.remove(0);
        }
    });
}

/// The oldest waiting description for an agent of this type (or of any type, failing that).
fn pending_take(probe: &dyn Probe, sid: &str, agent_type: &str) -> Option<String> {
    with_pending(probe, sid, |l| {
        let i = l
            .iter()
            .position(|p| p["agent_type"].as_str() == Some(agent_type))
            .or_else(|| (!l.is_empty()).then_some(0))?;
        let p = l.remove(i);
        p["description"]
            .as_str()
            .filter(|d| !d.is_empty())
            .map(str::to_string)
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Fake {
        pane: Option<&'static str>,
        pid: i64,
        alive: Vec<i64>,
        pending: PathBuf,
    }
    impl Probe for Fake {
        fn tmux(&self) -> Option<Tmux> {
            self.pane.map(|p| Tmux {
                session: "w".into(),
                window: "1".into(),
                pane: "0".into(),
                pane_id: p.into(),
                extra: Default::default(),
            })
        }
        fn branch(&self, _: &str) -> Option<String> {
            Some("feature".into())
        }
        fn agent_pid(&self) -> Option<i64> {
            Some(self.pid)
        }
        fn alive(&self, pid: i64) -> bool {
            self.alive.contains(&pid)
        }
        fn pending_dir(&self) -> Option<PathBuf> {
            Some(self.pending.clone())
        }
    }

    struct World {
        _t: Scratch,
        root: PathBuf,
        clock: Arc<Mutex<chrono::DateTime<chrono::Utc>>>,
        fake: Fake,
    }

    fn world(tag: &str) -> World {
        let dir =
            std::env::temp_dir().join(format!("baton-hook-event-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        World {
            root: dir.join("contexts"),
            fake: Fake {
                pane: Some("%3"),
                pid: 100,
                alive: vec![100],
                pending: dir.join("workers"),
            },
            _t: Scratch(dir),
            clock: Arc::new(Mutex::new(
                baton_state::parse_time("2026-12-03T18:00:00Z").unwrap(),
            )),
        }
    }

    impl World {
        fn store(&self, ctx: &str) -> Store {
            let c = self.clock.clone();
            Store::new(&self.root, ctx)
                .unwrap()
                .with_clock(move || *c.lock().unwrap())
        }
        fn tick(&self, secs: i64) {
            *self.clock.lock().unwrap() += chrono::Duration::seconds(secs);
        }
        fn fire(&self, who: &Who, payload: Value) {
            self.fire_as(Agent::ClaudeCode, who, payload);
        }
        fn fire_as(&self, agent: Agent, who: &Who, payload: Value) {
            let d = agent.decode(&payload).expect("decodes");
            apply(&self.store(&who.context), agent, who, &d, &self.fake).unwrap();
        }
        fn session(&self, ctx: &str, id: &str) -> Session {
            read::snapshot(&self.store(ctx).session_path(id)).unwrap()
        }
        fn task(&self, leaf: &str) -> baton_state::Task {
            read::snapshot(&self.store("jbh").task_path(leaf)).unwrap()
        }
        fn events(&self, ctx: &str, leaf: Option<&str>) -> Vec<Event> {
            read::Cursor::new(self.store(ctx).log_path(leaf))
                .read_new()
                .into_iter()
                .map(Result::unwrap)
                .collect()
        }
    }

    fn worker() -> Who {
        Who {
            context: "jbh".into(),
            role: "worker".into(),
            leaf: Some("jbh-1".into()),
            kind: "task".into(),
            branch: Some("jbh-1-x".into()),
            worktree: Some("/wt/jbh-1".into()),
            launch_dir: "/wt/jbh-1".into(),
        }
    }

    fn home() -> Who {
        Who {
            context: "jbh".into(),
            role: "home".into(),
            leaf: None,
            kind: "task".into(),
            branch: None,
            worktree: None,
            launch_dir: "/ws".into(),
        }
    }

    fn ev(name: &str, extra: Value) -> Value {
        let mut v = json!({"session_id": "s1", "hook_event_name": name, "cwd": "/wt/jbh-1",
                           "transcript_path": "/t/s1.jsonl"});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    }

    #[test]
    fn a_turn_ending_in_an_unrecorded_question_is_found() {
        let w = world("asks");
        let store = w.store("jbh");
        let q = "Merge?\n\n1. Yes (recommended)\n2. No\n\nReply with a number, or your own answer.";
        let since = "2026-12-03T18:00:00Z";
        let leaves = |who: &Who, m: &str| -> Vec<String> {
            unrecorded(&store, who, m, since)
                .into_iter()
                .map(|a| a.leaf.unwrap())
                .collect()
        };
        assert_eq!(leaves(&worker(), q), ["jbh-1"]);
        assert!(leaves(&worker(), "Shall I merge?").is_empty());
        // Home: only what a task's section asks.
        assert!(leaves(&home(), q).is_empty());
        let m = format!("### jbh-1\n{q}\n### jbh-2\nDone.\n### jbh-3\n{q}\n");
        assert_eq!(leaves(&home(), &m), ["jbh-1", "jbh-3"]);

        let asked = |at: &str| {
            let d =
                json!([{"id":"d1","question":"Else?","options":[],"status":"open","asked_at":at}]);
            store
                .update_task("jbh-1", true, |t| {
                    t.decisions = Some(baton_state::observed::Decision::observe(&d, at).unwrap())
                })
                .unwrap();
        };
        asked("2026-12-03T17:59:59Z");
        assert_eq!(
            leaves(&worker(), q),
            ["jbh-1"],
            "an earlier turn's question is not this one"
        );
        asked(since);
        assert!(
            leaves(&worker(), q).is_empty(),
            "the session recorded its own"
        );
        assert_eq!(leaves(&home(), &m), ["jbh-3"]);
    }

    #[test]
    fn the_ask_script_quotes_what_the_session_wrote() {
        let a = asks::Ask {
            leaf: Some("x-1".into()),
            question: "It's `$(touch no)`?\nReally".into(),
            options: vec!["--rec 9; \"a\"".into(), "b".into()],
            rec: Some(2),
        };
        let sh = ask_script("/no such/tracker.sh", &[a], "2026-12-03T18:00:00Z")
            .replace("bash '/no such/tracker.sh'", "printf '<%s>'");
        let out = std::process::Command::new("bash")
            .args(["-c", &sh])
            .env("BATON_ASK_SETTLE", "0")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "<ask><x-1><--question><It's `$(touch no)`?\nReally><--option><--rec 9; \"a\">\
             <--option><b><--rec><2><--by><turn-end><--unless-asked-since><2026-12-03T18:00:00Z>"
        );
    }

    #[test]
    fn session_start_takes_over_the_launch_record() {
        let w = world("launch");
        let launch = |ctx: &str, leaf: &str, pane: &str, dir: &str| {
            let mut l = baton_state::Launch::new(ctx, "2026-12-03T17:59:50Z");
            l.leaf = Some(leaf.into());
            l.launch_dir = dir.into();
            l.tmux = Some(Tmux {
                session: "w".into(),
                window: "1".into(),
                pane: "0".into(),
                pane_id: pane.into(),
                extra: Default::default(),
            });
            w.store(ctx).write_launch(l).unwrap();
        };
        let names = |ctx: &str| -> Vec<String> {
            w.store(ctx)
                .launches()
                .into_iter()
                .map(|(_, l)| l.unwrap().leaf.unwrap())
                .collect()
        };
        launch("jbh", "jbh-1", "%3", "/wt/jbh-1");
        launch("work", "wk-1", "%3", "/w/wk-1");
        launch("jbh", "jbh-2", "%7", "/wt/jbh-2");
        w.fire(&worker(), ev("SessionStart", json!({"source": "startup"})));
        assert_eq!(w.session("jbh", "s1").tmux.unwrap().pane_id, "%3");
        assert_eq!(names("jbh"), ["jbh-2"], "pane %3's record taken over");
        assert!(
            names("work").is_empty(),
            "a pane holds one launch, in any context"
        );

        // Nothing in the seat: the task's own record, launched in the same directory.
        launch("jbh", "jbh-1", "%9", "/wt/jbh-1");
        w.fire(&worker(), ev("SessionStart", json!({"source": "resume"})));
        assert_eq!(names("jbh"), ["jbh-2"]);
    }

    #[test]
    fn a_kiro_first_prompt_takes_over_a_seatless_record() {
        let w = world("launch-kiro");
        let mut l = baton_state::Launch::new("jbh", "2026-12-03T17:59:50Z");
        l.leaf = Some("jbh-1".into());
        l.launch_dir = "/wt/jbh-1".into();
        l.agent = "kiro".into();
        w.store("jbh").write_launch(l).unwrap();
        let who = worker();
        w.fire_as(
            Agent::Kiro,
            &who,
            json!({"session_id": "sess_k", "hook_event_name": "UserPromptSubmit",
                   "cwd": "/wt/jbh-1", "prompt": "run baton-resume"}),
        );
        assert!(w.store("jbh").launches().is_empty());
    }

    #[test]
    fn a_worker_turn_end_to_end() {
        let w = world("turn");
        let who = worker();
        w.fire(&who, ev("SessionStart", json!({"source": "startup"})));
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.role.as_str(), s.leaf.as_deref()),
            ("idle", "worker", Some("jbh-1"))
        );
        assert_eq!((s.pid, s.branch.as_deref()), (Some(100), Some("feature")));
        assert_eq!(s.tmux.unwrap().pane_id, "%3");
        assert_eq!(s.transcript.unwrap()["path"], "/t/s1.jsonl");
        let t = w.task("jbh-1");
        assert_eq!(
            (
                t.agent.as_deref(),
                t.branch.as_deref(),
                t.worktree.as_deref()
            ),
            (Some("claude-code"), Some("jbh-1-x"), Some("/wt/jbh-1"))
        );
        assert_eq!(t.last_activity.what, "session start");

        w.tick(5);
        w.fire(
            &who,
            ev("UserPromptSubmit", json!({"prompt": "run baton:resume"})),
        );
        w.fire(
            &who,
            ev(
                "PreToolUse",
                json!({"tool_name": "Bash", "tool_use_id": "t1"}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.tool_calls, s.last_tool.as_deref()),
            ("working", 1, Some("Bash"))
        );
        assert_eq!(s.last_prompt.as_deref(), Some("run baton:resume"));
        let t = w.task("jbh-1");
        assert_eq!(
            (t.last_prompt.as_deref(), t.last_tool.as_deref()),
            (Some("run baton:resume"), Some("Bash"))
        );

        w.fire(
            &who,
            ev(
                "UserPromptSubmit",
                json!({"prompt": "<task-notification>done</task-notification>"}),
            ),
        );
        assert_eq!(
            w.session("jbh", "s1").last_prompt.as_deref(),
            Some("run baton:resume"),
            "injected prompts are not the person's"
        );

        w.fire(
            &who,
            ev("Stop", json!({"last_assistant_message": "All done."})),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.last_message.as_deref()),
            ("idle", Some("All done."))
        );
        assert_eq!(w.task("jbh-1").last_message.as_deref(), Some("All done."));

        w.fire(&who, ev("SessionEnd", json!({"reason": "logout"})));
        let s = w.session("jbh", "s1");
        assert_eq!((s.status.as_str(), s.ended_at.is_some()), ("ended", true));

        let kinds: Vec<_> = w
            .events("jbh", Some("jbh-1"))
            .iter()
            .map(|e| e.kind.clone())
            .collect();
        assert_eq!(
            kinds,
            [
                "session-start",
                "prompt",
                "prompt",
                "turn-end",
                "session-end"
            ]
        );
        let evs = w.events("jbh", Some("jbh-1"));
        assert_eq!(evs[2].fields["from"], "agent");
        assert_eq!(evs[0].fields["resumed"], false);
        assert!(
            evs.iter()
                .all(|e| e.source == "hook:claude-code" && e.session_id.as_deref() == Some("s1"))
        );
        assert!(w.events("jbh", None).is_empty(), "nothing in the home log");
    }

    #[test]
    fn a_turn_end_marks_whether_the_declared_state_was_written_in_the_turn() {
        let w = world("declared");
        let who = worker();
        let declare = |at: &str| {
            let get = json!({"id": "jbh-1", "title": "t", "status": "in_progress",
                             "state": {"state": "waiting-on-review", "on": "PR #1", "at": at}});
            w.store("jbh")
                .update_task("jbh-1", true, |t| {
                    t.tracker = Some(baton_state::TrackerTask::from_get(&get, at).unwrap());
                })
                .unwrap();
        };
        let turn = |prompt: &str| {
            w.fire(&who, ev("UserPromptSubmit", json!({"prompt": prompt})));
            w.tick(30);
        };
        let stop = || {
            w.fire(&who, ev("Stop", json!({"last_assistant_message": "ok"})));
            w.session("jbh", "s1")
        };
        w.fire(&who, ev("SessionStart", json!({"source": "startup"})));
        w.tick(5);

        // Nothing declared at all.
        turn("go");
        assert_eq!(stop().declared_state.as_deref(), Some("none"));

        // Declared in this turn (after its prompt): current.
        w.tick(5);
        turn("open the PR");
        declare(&w.store("jbh").now());
        w.tick(5);
        let s = stop();
        assert_eq!(s.declared_state.as_deref(), Some("current"));
        assert_eq!(s.turn_started_at.as_deref(), Some("2026-12-03T18:00:40Z"));

        // A new turn clears it while it runs, and ends stale when it declares nothing.
        w.tick(60);
        w.fire(&who, ev("UserPromptSubmit", json!({"prompt": "merge it"})));
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.declared_state, s.turn_started_at.as_deref()),
            (None, Some("2026-12-03T18:02:15Z"))
        );
        w.tick(30);
        assert_eq!(stop().declared_state.as_deref(), Some("stale"));

        // A declared state with no readable time can't be shown current.
        turn("again");
        declare("not a time");
        assert_eq!(stop().declared_state.as_deref(), Some("stale"));

        // A home session has no task, so no marker.
        let h = home();
        let hev = |name: &str, extra: Value| {
            let mut v = ev(name, extra);
            v["session_id"] = json!("h1");
            v
        };
        w.fire(&h, hev("SessionStart", json!({"source": "startup"})));
        w.fire(&h, hev("UserPromptSubmit", json!({"prompt": "sweep"})));
        w.fire(&h, hev("Stop", json!({"last_assistant_message": "done"})));
        assert_eq!(w.session("jbh", "h1").declared_state, None);
    }

    #[test]
    fn questions_permissions_and_answers() {
        let w = world("ask");
        let who = worker();
        w.fire(&who, ev("SessionStart", json!({})));
        let ask = json!({"questions": [{"question": "Which layout?", "options": [{"label": "A"}, {"label": "B"}]}]});
        w.fire(
            &who,
            ev(
                "PreToolUse",
                json!({"tool_name": "AskUserQuestion", "tool_use_id": "q1", "tool_input": ask}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(s.status, "needs_input");
        let wt = s.waiting.unwrap();
        assert_eq!(
            (wt.kind.as_str(), wt.text.as_str(), wt.options.unwrap()),
            (
                "question",
                "Which layout?",
                vec!["A".to_string(), "B".into()]
            )
        );

        // A call side by side with the dialog leaves it open; the idle notification doesn't replace it.
        w.fire(&who, ev("PreToolUse", json!({"tool_name": "Read"})));
        w.fire(
            &who,
            ev(
                "Notification",
                json!({"notification_type": "idle_prompt", "message": "waiting"}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.waiting.unwrap().text.as_str()),
            ("needs_input", "Which layout?")
        );

        w.fire(
            &who,
            ev(
                "PostToolUse",
                json!({"tool_name": "AskUserQuestion", "tool_use_id": "q1",
            "tool_response": {"answers": {"Which layout?": "B"}}}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!((s.status.as_str(), s.waiting.is_none()), ("working", true));

        w.fire(
            &who,
            ev(
                "PermissionRequest",
                json!({"tool_name": "Write", "tool_input": {"file_path": "/x/y.rs"}}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(s.status, "needs_permission");
        assert_eq!(s.waiting.unwrap().text, "Write: /x/y.rs");
        w.tick(3);
        w.fire(&who, ev("PreToolUse", json!({"tool_name": "Write"})));
        assert_eq!(
            w.session("jbh", "s1").status,
            "working",
            "the permission was granted"
        );

        let evs = w.events("jbh", Some("jbh-1"));
        let kinds: Vec<_> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["session-start", "question", "answer", "permission"]);
        assert_eq!(evs[1].fields["options"], json!(["A", "B"]));
        assert_eq!(evs[2].fields["text"], "Which layout? → B");
        assert_eq!(evs[3].fields["resource"], "/x/y.rs");
    }

    #[test]
    fn a_dismissed_dialog_goes_idle() {
        let w = world("dismiss");
        let who = worker();
        w.fire(
            &who,
            ev(
                "PreToolUse",
                json!({"tool_name": "ExitPlanMode", "tool_input": {"plan": "Do it"}}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.waiting.as_ref().unwrap().kind.as_str()),
            ("needs_input", "dialog")
        );
        assert_eq!(
            s.pid,
            Some(100),
            "a session first seen mid-way still gets its seat"
        );
        w.fire(
            &who,
            ev("PostToolUseFailure", json!({"tool_name": "ExitPlanMode"})),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (
                s.status.as_str(),
                s.waiting.is_none(),
                s.idle_since.is_some()
            ),
            ("idle", true, true)
        );
    }

    #[test]
    fn sub_agents_become_worker_events_and_leave_status_alone() {
        let w = world("workers");
        let who = home();
        w.fire(&who, ev("SessionStart", json!({})));
        w.fire(
            &who,
            ev(
                "PreToolUse",
                json!({"tool_name": "Agent", "tool_use_id": "c1",
            "tool_input": {"description": "jbh-9: survey", "subagent_type": "Explore"}}),
            ),
        );
        w.fire(
            &who,
            ev(
                "SubagentStart",
                json!({"agent_id": "a1", "agent_type": "Explore"}),
            ),
        );
        w.fire(
            &who,
            ev("Stop", json!({"last_assistant_message": "started"})),
        );
        w.fire(
            &who,
            ev("PreToolUse", json!({"tool_name": "Read", "agent_id": "a1"})),
        );
        w.fire(
            &who,
            ev(
                "Stop",
                json!({"agent_id": "a1", "last_assistant_message": "inner"}),
            ),
        );
        let s = w.session("jbh", "s1");
        assert_eq!(
            (s.status.as_str(), s.last_message.as_deref()),
            ("idle", Some("started"))
        );
        w.fire(&who, ev("SubagentStop", json!({"agent_id": "a1", "agent_type": "Explore", "last_assistant_message": "report"})));
        let evs = w.events("jbh", None);
        let kinds: Vec<_> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["session-start", "worker-start", "turn-end", "worker-stop"]
        );
        assert_eq!(evs[1].fields["description"], "jbh-9: survey");
        assert_eq!(evs[1].fields["worker_id"], "a1");
        assert_eq!(evs[3].fields["report"], "report");
        assert!(
            std::fs::read_dir(&w.fake.pending).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".json"))
        );
        assert!(
            !w.store("jbh").dir().join("tasks").exists(),
            "a home session has no task"
        );
    }

    #[test]
    fn a_new_session_in_the_same_seat_retires_the_old() {
        let mut w = world("seat");
        let who = worker();
        w.fire(&who, ev("SessionStart", json!({})));
        // /clear: same process, new id.
        w.fire(
            &who,
            ev(
                "SessionStart",
                json!({"session_id": "s2", "source": "clear"}),
            ),
        );
        assert_eq!(w.session("jbh", "s1").status, "ended");
        assert_eq!(w.session("jbh", "s2").status, "idle");
        // Same pane, the old process gone: replaced, in another context too.
        let mut other = home();
        other.context = "work".into();
        w.fake.pid = 200;
        w.fake.alive = vec![200];
        w.fire(&other, ev("SessionStart", json!({"session_id": "s3"})));
        assert_eq!(w.session("jbh", "s2").status, "ended");
        // Same pane, the old process alive: a nested session, kept.
        w.fake.pid = 300;
        w.fake.alive = vec![200, 300];
        w.fire(&who, ev("SessionStart", json!({"session_id": "s4"})));
        assert_eq!(w.session("work", "s3").status, "idle");
        let ends: Vec<_> = w
            .events("jbh", Some("jbh-1"))
            .into_iter()
            .filter(|e| e.kind == "session-end")
            .collect();
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[0].session_id.as_deref(), Some("s1"));
    }

    fn with_decisions(w: &World, decisions: Value) {
        let s = w.store("jbh");
        let at = s.now();
        let d = baton_state::observed::Decision::observe(&decisions, &at).unwrap();
        s.update_task("jbh-1", true, move |t| t.decisions = Some(d))
            .unwrap();
    }

    fn decision(id: &str, status: &str, q: &str) -> Value {
        json!({"id": id, "question": q, "options": [], "status": status, "replies": []})
    }

    #[test]
    fn a_prompt_to_a_worker_lists_its_unresolved_decisions() {
        let w = world("dnote");
        let who = worker();
        let s = w.store("jbh");
        assert_eq!(decisions_note(&s, &who, "hi"), None, "no task file");
        with_decisions(
            &w,
            json!([
                decision("d0000001", "resolved", "Old one?"),
                decision("d0000002", "open", "Which  way\nshould it swing?"),
                decision("d0000003", "answered", "Merge now?"),
            ]),
        );
        let n = decisions_note(&s, &who, "swing left").unwrap();
        assert!(
            n.starts_with("baton: jbh-1 has 2 unresolved decision(s)"),
            "{n}"
        );
        assert!(
            n.contains("- d0000002 (open): Which way should it swing?"),
            "{n}"
        );
        assert!(n.contains("- d0000003 (answered): Merge now?"), "{n}");
        assert!(!n.contains("d0000001"), "resolved ones are left out: {n}");
        assert!(n.contains("--supersedes <id>"), "{n}");
        assert!(n.contains("tracker.sh resolve jbh-1 <id>"), "{n}");

        assert_eq!(decisions_note(&s, &home(), "hi"), None, "home sessions");
        assert_eq!(
            decisions_note(&s, &who, "<task-notification>x"),
            None,
            "injected prompts"
        );
    }

    #[test]
    fn the_note_lists_five_and_counts_the_rest() {
        let w = world("dnote5");
        let all: Vec<Value> = (0..7)
            .map(|i| decision(&format!("d000000{i}"), "open", &"q".repeat(300)))
            .collect();
        with_decisions(&w, Value::Array(all));
        let n = decisions_note(&w.store("jbh"), &worker(), "x").unwrap();
        assert!(n.contains("d0000004") && !n.contains("d0000005"), "{n}");
        assert!(
            n.contains("- and 2 more (tracker.sh decisions jbh-1)"),
            "{n}"
        );
        assert!(n.lines().nth(1).unwrap().ends_with('…'), "{n}");
    }

    #[test]
    fn no_note_when_every_decision_is_resolved() {
        let w = world("dnote0");
        with_decisions(&w, json!([decision("d0000001", "resolved", "Done?")]));
        assert_eq!(decisions_note(&w.store("jbh"), &worker(), "x"), None);
    }

    #[test]
    fn activity_is_coalesced_but_changes_are_not() {
        let w = world("coalesce");
        let who = worker();
        w.fire(&who, ev("SessionStart", json!({})));
        w.fire(&who, ev("PreToolUse", json!({"tool_name": "Bash"})));
        let path = w.store("jbh").task_path("jbh-1");
        let before = std::fs::read_to_string(&path).unwrap();
        w.tick(10);
        w.fire(&who, ev("PreToolUse", json!({"tool_name": "Bash"})));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "same tool within the minute"
        );
        w.tick(60);
        w.fire(&who, ev("PreToolUse", json!({"tool_name": "Bash"})));
        assert_eq!(w.task("jbh-1").last_activity.at, "2026-12-03T18:01:10Z");
    }

    #[test]
    fn home_start_prunes() {
        let w = world("prune");
        let s = w.store("jbh");
        s.update_session("old", true, |x| {
            x.status = "ended".into();
            x.ended_at = Some("2026-11-01T00:00:00Z".into());
        })
        .unwrap();
        w.fire(&home(), ev("SessionStart", json!({})));
        assert!(!s.session_path("old").exists());
    }

    #[test]
    fn refresh_is_asked_for_when_stale_and_quiet() {
        let t = |s: &str| baton_state::parse_time(s);
        let now = t("2026-12-04T12:00:00Z").unwrap();
        assert!(refresh_due(None, None, now), "never read");
        assert!(
            refresh_due(t("2026-12-04T11:40:00Z"), None, now),
            "20 min old"
        );
        assert!(
            !refresh_due(t("2026-12-04T11:50:00Z"), None, now),
            "10 min old: fresh"
        );
        assert!(
            !refresh_due(None, t("2026-12-04T11:58:00Z"), now),
            "asked 2 min ago: wait"
        );
        assert!(refresh_due(None, t("2026-12-04T11:54:00Z"), now));
    }

    #[test]
    fn helpers() {
        assert_eq!(
            notification_status("permission_prompt", ""),
            Some(("needs_permission", "permission"))
        );
        assert_eq!(
            notification_status("other", "Should I go on?"),
            Some(("needs_input", "question"))
        );
        assert_eq!(notification_status("other", "fyi"), None);
        assert_eq!(
            describe("Bash", &json!({"command": "ls"})),
            ("Bash: ls".into(), None)
        );
        assert_eq!(describe("Mystery", &Value::Null).0, "Mystery");
        assert!(
            describe("X", &json!({"k": "v".repeat(500)}))
                .0
                .ends_with('…')
        );
        assert_eq!(
            questions("AskUserQuestion", &json!({})),
            vec![("A question".to_string(), vec![])]
        );
        assert!(within("2026-12-03T18:00:00Z", "2026-12-03T18:00:01Z", 2));
        assert!(!within("2026-12-03T18:00:00Z", "2026-12-03T18:00:02Z", 2));
        assert!(injected("  [SYSTEM NOTIFICATION x"));
    }

    #[test]
    fn a_kiro_prompt_opens_the_session_and_its_late_start_changes_nothing() {
        let mut w = world("kiro");
        let who = worker();
        let kev = |name: &str, extra: Value| {
            let mut v =
                json!({"session_id": "sess_k", "hook_event_name": name, "cwd": "/wt/jbh-1"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            v
        };
        // A new launch: kiro fires the first prompt before SessionStart.
        w.fire_as(
            Agent::Kiro,
            &who,
            kev("UserPromptSubmit", json!({"prompt": "run baton-resume"})),
        );
        let s = w.session("jbh", "sess_k");
        assert_eq!((s.status.as_str(), s.agent.as_str()), ("working", "kiro"));
        assert_eq!(
            (s.pid, s.tmux.as_ref().unwrap().pane_id.as_str()),
            (Some(100), "%3")
        );
        assert!(s.transcript.is_none());
        w.tick(1);
        w.fire_as(Agent::Kiro, &who, kev("SessionStart", json!({})));
        assert_eq!(
            w.session("jbh", "sess_k").status,
            "working",
            "the late start keeps the turn"
        );
        let kinds: Vec<_> = w
            .events("jbh", Some("jbh-1"))
            .iter()
            .map(|e| e.kind.clone())
            .collect();
        assert_eq!(
            kinds,
            ["session-start", "prompt"],
            "one start, before the prompt"
        );

        w.fire_as(
            Agent::Kiro,
            &who,
            kev(
                "PreToolUse",
                json!({"tool_name": "execute_bash",
                                                                 "tool_input": {"command": "ls"}}),
            ),
        );
        w.fire_as(Agent::Kiro, &who, kev("Stop", json!({})));
        let s = w.session("jbh", "sess_k");
        assert_eq!(
            (s.status.as_str(), s.last_tool.as_deref()),
            ("idle", Some("execute_bash"))
        );
        w.fire_as(Agent::Kiro, &who, kev("SessionEnd", json!({})));
        assert_eq!(w.session("jbh", "sess_k").status, "ended");

        // --resume-id: no SessionStart, a new process; the prompt reopens the session.
        w.tick(60);
        w.fake.pid = 200;
        w.fake.alive = vec![200];
        w.fire_as(
            Agent::Kiro,
            &who,
            kev("UserPromptSubmit", json!({"prompt": "carry on"})),
        );
        let s = w.session("jbh", "sess_k");
        assert_eq!(
            (s.status.as_str(), s.pid, s.ended_at.as_deref()),
            ("working", Some(200), None)
        );
        let starts: Vec<_> = w
            .events("jbh", Some("jbh-1"))
            .into_iter()
            .filter_map(|e| match e.body()? {
                Body::SessionStart { resumed, .. } => Some(resumed),
                _ => None,
            })
            .collect();
        assert_eq!(starts, [None, Some(true)]);

        // A later prompt to the live session is only a prompt.
        w.fire_as(Agent::Kiro, &who, kev("Stop", json!({})));
        w.fire_as(
            Agent::Kiro,
            &who,
            kev("UserPromptSubmit", json!({"prompt": "next"})),
        );
        let n = w
            .events("jbh", Some("jbh-1"))
            .iter()
            .filter(|e| matches!(e.body(), Some(Body::SessionStart { .. })))
            .count();
        assert_eq!(n, 2);
    }
}
