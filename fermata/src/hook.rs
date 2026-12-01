//! `fermata hook <event>`: Claude Code hook handlers that keep the session records current.
//!
//! Each reads the hook JSON on stdin and updates the session's record through `Store`. A hook
//! must never block or slow Claude, so `main` always exits 0 and errors only reach the log.
use crate::model::Prompt;
use crate::prompts;
use crate::store::{Kind, Record, Store, now};
use anyhow::{Result, bail};
use serde_json::{Value, json};

pub const EVENTS: &[&str] = &[
    "session-start",
    "session-end",
    "notification",
    "stop",
    "subagent-stop",
    "user-prompt-submit",
    "pre-tool-use",
    "permission-request",
    "post-tool-use",
    "post-tool-use-failure",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tmux {
    pub session: String,
    pub window: String,
    pub pane: String,
    /// The stable `%NN` pane id (`$TMUX_PANE`).
    pub pane_id: String,
}

impl Tmux {
    pub fn target(&self) -> String {
        format!("{}:{}.{}", self.session, self.window, self.pane)
    }
}

/// What a hook learns from its environment rather than its payload.
pub trait Probe {
    fn tmux(&self) -> Option<Tmux>;
    fn branch(&self, cwd: &str) -> String;
    /// The Claude Code process that ran this hook.
    fn claude_pid(&self) -> i64;
    /// Whether a process with this pid still exists.
    fn alive(&self, pid: i64) -> bool;
    /// Whether `cwd` is in a linked git worktree (a task's), not a primary checkout or none.
    fn linked_worktree(&self, cwd: &str) -> bool;
    /// The task ids an Agent description is checked against: `Some` only when the context
    /// owning `cwd` sets `workers.warn_unlinked` and its last task list is cached.
    fn agent_ids(&self, cwd: &str) -> Option<Vec<String>>;
    /// The task whose worktree `cwd` is in, from baton's identity carrier.
    fn task_of(&self, cwd: &str) -> Option<String>;
    /// Start `fermata prompts sync` without waiting for it.
    fn spawn_sync(&self);
}

pub struct RealProbe;

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let o = std::process::Command::new(cmd)
        .args(args)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

impl Probe for RealProbe {
    fn tmux(&self) -> Option<Tmux> {
        std::env::var_os("TMUX")?;
        let pane_id = std::env::var("TMUX_PANE").unwrap_or_default();
        let mut args = vec!["display-message", "-p"];
        if !pane_id.is_empty() {
            args.extend(["-t", &pane_id]);
        }
        args.push("#{session_name}\t#{window_index}\t#{pane_index}");
        let out = output("tmux", &args)?;
        let mut it = out.split('\t').map(str::to_string);
        Some(Tmux {
            session: it.next()?,
            window: it.next()?,
            pane: it.next()?,
            pane_id,
        })
    }

    fn branch(&self, cwd: &str) -> String {
        output("git", &["-C", cwd, "rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default()
    }

    fn claude_pid(&self) -> i64 {
        // Claude runs hooks through a shell (and the plugin through a wrapper script), so skip
        // shells that did not exec; at most three hops.
        let mut pid = std::os::unix::process::parent_id() as i64;
        for _ in 0..3 {
            let Some(line) = output("ps", &["-o", "ppid=,comm=", "-p", &pid.to_string()]) else {
                break;
            };
            let mut it = line.split_whitespace();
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
        pid
    }

    fn linked_worktree(&self, cwd: &str) -> bool {
        let Some(out) = output(
            "git",
            &[
                "-C",
                cwd,
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
            ],
        ) else {
            return false;
        };
        let mut it = out.lines();
        matches!((it.next(), it.next()), (Some(d), Some(c)) if d != c)
    }

    fn agent_ids(&self, cwd: &str) -> Option<Vec<String>> {
        let contexts: Vec<_> = crate::config::workspaces()
            .ok()?
            .iter()
            .filter_map(|w| crate::config::load_context(w).ok())
            .collect();
        let c = crate::config::context_of_path(&contexts, std::path::Path::new(cwd))?;
        let on = c.adapter.as_ref()?.workers.as_ref()?.warn_unlinked;
        let disk = crate::cache::DiskCache::new(crate::cache::DiskCache::default_dir());
        let st: Value = disk.get_any(&format!("tracker-{}", c.name))?;
        let ids: Vec<String> = st["tasks"]
            .as_array()?
            .iter()
            .filter_map(|t| t["id"].as_str().map(str::to_string))
            .collect();
        (on && !ids.is_empty()).then_some(ids)
    }

    fn task_of(&self, cwd: &str) -> Option<String> {
        let dir = output("git", &["-C", cwd, "rev-parse", "--absolute-git-dir"])?;
        let p = std::path::Path::new(&dir).join("baton-identity");
        let c = crate::worktrees::parse_carrier(&std::fs::read_to_string(p).ok()?)?;
        Some(c.leaf).filter(|l| !l.is_empty())
    }

    fn spawn_sync(&self) {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let r = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args(["prompts", "sync"])
                // In a hook this names fermata's own plugin, which is not where baton is.
                .env_remove("CLAUDE_PLUGIN_ROOT")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
        });
        if let Err(e) = r {
            crate::log::warn(format!("start prompts sync: {e}"));
        }
    }

    fn alive(&self, pid: i64) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: kill(2) with signal 0 only checks existence; EPERM still means it exists.
        pid > 0
            && (unsafe { libc::kill(pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// Run one hook. `input` is the hook's stdin. `Some` is JSON for the hook to print on stdout.
pub fn run(event: &str, input: &str, store: &Store, probe: &dyn Probe) -> Result<Option<String>> {
    let data: Value = serde_json::from_str(input).unwrap_or(Value::Null);
    let id = s(&data, "session_id");
    if !crate::store::valid_id(id) {
        bail!("{event}: no usable session_id");
    }
    let open = || {
        let r = store.read(Kind::Live, id);
        r.map(|r| prompts::open_ids(&r)).unwrap_or_default()
    };
    let before = open();
    let r = handle(event, &data, id, store, probe);
    // A question opened or closed; a starting session may also have retired another's record.
    if open() != before || (event == "session-start" && prompts::any(store)) {
        probe.spawn_sync();
    }
    r?;
    if event == "pre-tool-use"
        && let Some((desc, out)) = agent_warning(&data, probe)
    {
        store.log(id, &format!("AGENT_UNLINKED: {}", summarise(&desc)))?;
        return Ok(Some(out));
    }
    Ok(None)
}

/// The Agent-call safety net: a home session (not in a task worktree) starting an Agent whose
/// description names none of its context's task ids. Opt-in per context; never blocks the call.
fn agent_warning(data: &Value, probe: &dyn Probe) -> Option<(String, String)> {
    if !matches!(s(data, "tool_name"), "Agent" | "Task") {
        return None;
    }
    let cwd = s(data, "cwd");
    if cwd.is_empty() || probe.linked_worktree(cwd) {
        return None;
    }
    let ids = probe.agent_ids(cwd)?;
    let desc = data["tool_input"]["description"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if ids.iter().any(|i| crate::sessions::contains_id(&desc, i)) {
        return None;
    }
    let msg = format!(
        "fermata: this Agent's description ({desc:?}) names no task id, so fermata cannot link \
         the worker to its task. If the work belongs to a task, start the description with \
         `<task-id>: `."
    );
    let out = json!({
        "systemMessage": msg,
        "hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": msg},
    });
    Some((desc, out.to_string()))
}

fn handle(event: &str, data: &Value, id: &str, store: &Store, probe: &dyn Probe) -> Result<()> {
    match event {
        "session-start" => session_start(data, id, store, probe),
        "session-end" => session_end(data, id, store),
        "notification" => notification(data, id, store),
        "stop" => {
            touch(store, id, data, |r, t| {
                r.insert("status".into(), "idle".into());
                r.insert("status_message".into(), "Waiting for input".into());
                r.insert("idle_since".into(), t.into());
                clear_prompt(r);
                let last = prompts::tail(s(data, "last_assistant_message"));
                r.insert("last_message".into(), last.into());
            })?;
            // The idle_prompt notification overwrites this status later, so only the log shows it.
            store.log(id, "STOP")?;
            record_turn(data, id, store, probe, |tp| {
                crate::turns::close(store, id, tp).map(|_| ())
            });
            Ok(())
        }
        // A subagent finishing says nothing about the main session, which may still be working
        // or waiting on you, so this only records activity.
        "subagent-stop" => {
            touch(store, id, data, |_, _| {})?;
            store.log(id, &subagent_stop_line(data))
        }
        "user-prompt-submit" => {
            let prompt = s(data, "prompt");
            let summary = summarise(prompt);
            let human = !injected(prompt);
            touch(store, id, data, |r, _| {
                r.insert("status".into(), "working".into());
                r.insert("status_message".into(), "".into());
                if human {
                    r.insert("last_prompt".into(), summary.clone().into());
                }
                r.insert("idle_since".into(), Value::Null);
                r.insert("last_message".into(), Value::Null);
                clear_prompt(r);
            })?;
            let tag = if human { "PROMPT" } else { "AGENT_MESSAGE" };
            store.log(id, &format!("{tag}: {summary}"))?;
            record_turn(data, id, store, probe, |tp| {
                crate::turns::open(store, id, tp, prompt)
            });
            let pane = std::env::var("TMUX_PANE").unwrap_or_default();
            match crate::delivery::mark_received(store, id, &pane, prompt) {
                Ok(ids) if !ids.is_empty() => {
                    store.log(id, &format!("RECEIVED: delivery {}", ids.join(", ")))
                }
                Ok(_) => Ok(()),
                Err(e) => {
                    crate::log::warn(format!("mark deliveries received: {e:#}"));
                    Ok(())
                }
            }
        }
        "pre-tool-use" => pre_tool_use(data, id, store, probe),
        "permission-request" => {
            let tool = s(data, "tool_name");
            if DIALOG_TOOLS.contains(&tool) {
                return Ok(());
            }
            let text = prompts::ask_text(tool, &data["tool_input"]);
            touch(store, id, data, |r, _| {
                r.insert("ask".into(), text.into());
            })
        }
        "post-tool-use" | "post-tool-use-failure" => dialog_done(event, data, id, store),
        other => bail!(
            "unknown hook event {other:?} (expected one of {})",
            EVENTS.join(", ")
        ),
    }
}

/// Run a turn-record step for an orchestrator session: not a subagent's, and not a session that
/// started in a task's worktree. A failure only reaches the log.
fn record_turn(
    data: &Value,
    id: &str,
    store: &Store,
    probe: &dyn Probe,
    f: impl FnOnce(&str) -> Result<()>,
) {
    let rec = store.read(Kind::Live, id).unwrap_or_default();
    let field = |k: &str| match rec.get(k).and_then(Value::as_str) {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => String::new(),
    };
    // The session's own directory: its cwd can move into a worktree mid-session.
    let home = match field("worktree") {
        w if w.is_empty() => s(data, "cwd").to_string(),
        w => w,
    };
    if !s(data, "agent_id").is_empty() || (!home.is_empty() && probe.linked_worktree(&home)) {
        return;
    }
    let tp = match s(data, "transcript_path") {
        "" => field("transcript_path"),
        p => p.to_string(),
    };
    if let Err(e) = f(&tp) {
        crate::log::warn(format!("turn record: {e:#}"));
    }
}

/// A dialog tool returned: answered (`post-tool-use`), or dismissed or rejected
/// (`post-tool-use-failure`). Only the dialog this call opened is cleared.
fn dialog_done(event: &str, data: &Value, id: &str, store: &Store) -> Result<()> {
    if !DIALOG_TOOLS.contains(&s(data, "tool_name")) {
        return Ok(());
    }
    let Some(rec) = store.read(Kind::Live, id) else {
        return Ok(());
    };
    let call = s(data, "tool_use_id");
    let ours = |r: &Record| {
        let open = r.get("prompt").and_then(|p| p["tool_use_id"].as_str());
        call.is_empty() || open.is_none_or(|o| o.is_empty() || o == call)
    };
    if !ours(&rec) {
        return Ok(());
    }
    let failed = event == "post-tool-use-failure";
    if !failed && s(data, "tool_name") == "AskUserQuestion" {
        prompts::answer(store, &prompts::open_ids(&rec), &data["tool_response"])?;
    }
    touch(store, id, data, |r, t| {
        if !ours(r) {
            return;
        }
        // A dismissed dialog usually ends the turn, and no Stop follows.
        let (status, idle) = match failed {
            true => ("idle", Value::from(t)),
            false => ("working", Value::Null),
        };
        r.insert("status".into(), status.into());
        r.insert("idle_since".into(), idle);
        clear_prompt(r);
    })?;
    if failed {
        store.log(
            id,
            &format!(
                "DIALOG_CLOSED: {} failed or was dismissed",
                s(data, "tool_name")
            ),
        )?;
    }
    Ok(())
}

fn clear_prompt(r: &mut Record) {
    for k in ["prompt_open", "prompt", "ask"] {
        r.insert(k.into(), Value::Null);
    }
}

/// The open question or plan dialog; a permission one may be gone without a trace.
fn open_dialog(r: &Record) -> Option<Prompt> {
    let p: Prompt = serde_json::from_value(r.get("prompt")?.clone()).ok()?;
    matches!(p.kind.as_str(), "question" | "plan").then_some(p)
}

/// Whether a call by `agent` says nothing about the open dialog: another agent's, or one of the
/// calls Claude made side by side with it.
fn beside(p: &Prompt, agent: &str, t: &str) -> bool {
    let ts = crate::util::parse_ts;
    let gap = ts(t).zip(ts(&p.at)).map(|(a, b)| a - b);
    p.agent != agent || gap.is_some_and(|g| g < chrono::Duration::seconds(2))
}

fn pre_tool_use(data: &Value, id: &str, store: &Store, probe: &dyn Probe) -> Result<()> {
    let (tool, agent, input) = (
        s(data, "tool_name"),
        s(data, "agent_id"),
        &data["tool_input"],
    );
    let dialog = DIALOG_TOOLS.contains(&tool);
    let (mut qs, mut ids, mut task) = (vec![], vec![], None);
    if tool == "AskUserQuestion" && store.read(Kind::Live, id).is_some() {
        task = probe.task_of(s(data, "cwd"));
        if task.is_some() {
            qs = prompts::questions(input);
            ids = qs.iter().map(|_| prompts::mint_id()).collect();
        }
    }
    let prompt =
        dialog.then(|| prompts::of_tool(tool, input, ids.clone(), agent, s(data, "tool_use_id")));
    let prompt = serde_json::to_value(prompt)?;
    touch(store, id, data, |r, t| {
        let n = r.get("tool_calls").and_then(Value::as_u64).unwrap_or(0);
        r.insert("last_tool".into(), tool.into());
        r.insert("tool_calls".into(), (n + 1).into());
        if !dialog && open_dialog(r).is_some_and(|p| beside(&p, agent, t)) {
            return;
        }
        r.insert("status".into(), "working".into());
        r.insert("idle_since".into(), Value::Null);
        // A dialog tool opens a prompt in the pane; any other tool means it closed.
        clear_prompt(r);
        if dialog {
            r.insert("prompt_open".into(), tool.into());
            r.insert("prompt".into(), prompt);
        }
    })?;
    match task {
        Some(task) => prompts::pose(store, &task, id, s(data, "cwd"), &qs, &ids),
        None => Ok(()),
    }
}

/// Update an existing live record and stamp `last_activity`; no record means not ours to track.
fn touch(store: &Store, id: &str, data: &Value, f: impl FnOnce(&mut Record, &str)) -> Result<()> {
    let t = now();
    let tp = s(data, "transcript_path").to_string();
    store.update(Kind::Live, id, |r| {
        f(r, &t);
        r.insert("last_activity".into(), t.clone().into());
        if !tp.is_empty() {
            r.insert("transcript_path".into(), tp.into());
        }
    })?;
    Ok(())
}

/// Claude Code also fires `UserPromptSubmit` for messages it injects on an agent's or the
/// system's behalf; those are not the human's last prompt.
const INJECTED: &[&str] = &[
    "<agent-message",
    "<task-notification",
    "[SYSTEM NOTIFICATION",
];

/// Tools that put a dialog in the pane, which keystrokes typed into it would answer.
const DIALOG_TOOLS: &[&str] = &["AskUserQuestion", "ExitPlanMode"];

pub fn injected(prompt: &str) -> bool {
    let p = prompt.trim_start();
    INJECTED.iter().any(|m| p.starts_with(m))
}

/// `SUBAGENT_STOP`, plus the agent's type and id when the payload carries them.
fn subagent_stop_line(data: &Value) -> String {
    let mut line = "SUBAGENT_STOP".to_string();
    for (k, label) in [("agent_type", "type"), ("agent_id", "id")] {
        match s(data, k) {
            "" => {}
            v => line += &format!(" {label}={v}"),
        }
    }
    line
}

fn summarise(prompt: &str) -> String {
    let one = prompt.replace('\n', " ");
    if one.chars().count() > 120 {
        one.chars().take(120).collect::<String>() + "…"
    } else {
        one
    }
}

/// Map a notification to a status. Claude Code sends top-level `notification_type`
/// (`permission_prompt`, `idle_prompt`, …); ccmon read a nested object, which is still accepted.
fn notification_status(kind: &str, message: &str) -> Option<&'static str> {
    let k: String = kind
        .chars()
        .filter(|c| *c != '_')
        .collect::<String>()
        .to_lowercase();
    match k.as_str() {
        "permissionprompt" => Some("needs_permission"),
        "idleprompt" | "elicitationdialog" => Some("needs_input"),
        "authsuccess" => Some("working"),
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
            ASKS.iter().any(|a| m.contains(a)).then_some("needs_input")
        }
    }
}

/// The dialog a notification announces, if any.
fn dialog_kind(kind: &str) -> Option<&'static str> {
    match kind.replace('_', "").to_lowercase().as_str() {
        "permissionprompt" => Some("permission"),
        "elicitationdialog" => Some("elicitation"),
        _ => None,
    }
}

fn notification(data: &Value, id: &str, store: &Store) -> Result<()> {
    let pick = |k: &str| match s(data, k) {
        "" => data["notification"][if k == "notification_type" { "type" } else { k }]
            .as_str()
            .unwrap_or("")
            .to_string(),
        v => v.to_string(),
    };
    let (kind, message) = (pick("notification_type"), pick("message"));
    let Some(status) = notification_status(&kind, &message) else {
        return store.log(
            id,
            &format!("NOTIFICATION (ignored) type='{kind}' message='{message}'"),
        );
    };
    touch(store, id, data, |r, t| {
        r.insert("status".into(), status.into());
        let msg = if message.is_empty() { &kind } else { &message };
        r.insert("status_message".into(), msg.clone().into());
        let idle = if status == "working" {
            Value::Null
        } else {
            t.into()
        };
        r.insert("idle_since".into(), idle);
        // idle_prompt can fire while a dialog is still open, so only a new dialog changes this.
        // A question's own notification must not replace the question.
        if let Some(p) = dialog_kind(&kind).filter(|_| open_dialog(r).is_none()) {
            let ask = r.get("ask").and_then(Value::as_str);
            let prompt = json!(prompts::of_notification(p, msg, ask));
            r.insert("prompt_open".into(), p.into());
            r.insert("prompt".into(), prompt);
        }
    })?;
    store.log(id, &format!("NOTIFICATION {kind}: {message}"))
}

fn session_start(data: &Value, id: &str, store: &Store, probe: &dyn Probe) -> Result<()> {
    let cwd = match s(data, "cwd") {
        "" => std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        c => c.to_string(),
    };
    let tmux = probe.tmux();
    let target = tmux.as_ref().map(Tmux::target).unwrap_or_default();
    let branch = probe.branch(&cwd);
    let pid = probe.claude_pid();
    let t = now();
    store.locked(|| -> Result<()> {
        retire_seat(store, probe, id, &target, pid, &t);
        let mut rec = match store.read(Kind::Live, id) {
            Some(r) => r,
            None => {
                // A session reopened after a save+close gets its description back.
                let desc = store
                    .read(Kind::Closed, id)
                    .and_then(|c| c.get("description").cloned())
                    .unwrap_or_else(|| "".into());
                store.remove(Kind::Closed, id);
                let Value::Object(m) = json!({
                    "session_id": id, "last_prompt": "", "last_tool": "", "description": desc,
                    "session_start": t, "tool_calls": 0,
                }) else {
                    unreachable!()
                };
                m
            }
        };
        let tm = tmux.unwrap_or_default();
        for (k, v) in [
            ("claude_pid", json!(pid)),
            ("tmux_target", json!(target)),
            ("tmux_session", json!(tm.session)),
            ("tmux_window", json!(tm.window)),
            ("tmux_pane", json!(tm.pane)),
            ("tmux_pane_id", json!(tm.pane_id)),
            ("worktree", json!(cwd)),
            ("branch", json!(branch)),
            ("status", json!("idle")),
            ("status_message", json!("")),
            ("last_activity", json!(t)),
            ("idle_since", json!(t)),
            ("prompt_open", Value::Null),
            ("prompt", Value::Null),
            ("ask", Value::Null),
            ("last_message", Value::Null),
        ] {
            rec.insert(k.into(), v);
        }
        if let tp @ Value::String(_) = &data["transcript_path"] {
            rec.insert("transcript_path".into(), tp.clone());
        }
        store.write(Kind::Live, id, &rec)
    })?
}

/// Retire older records in the seat this session now occupies: the same tmux pane (only when
/// there is one, or every non-tmux session would match), or the same Claude process. A pane
/// record whose process still runs is kept: that is a nested `claude` started from its shell.
fn retire_seat(store: &Store, probe: &dyn Probe, id: &str, target: &str, pid: i64, t: &str) {
    for old in store.live_ids().into_iter().filter(|o| o != id) {
        let Some(mut rec) = store.read(Kind::Live, &old) else {
            continue;
        };
        let old_pid = rec.get("claude_pid").and_then(Value::as_i64);
        let same_pane =
            !target.is_empty() && rec.get("tmux_target").and_then(Value::as_str) == Some(target);
        if old_pid == Some(pid) {
            // Same process, new id: `/clear` or a fork. The old record is simply gone.
            store.remove(Kind::Live, &old);
            let _ = store.log(&old, &format!("Session cleared - new session_id: {id}"));
        } else if same_pane && !old_pid.is_some_and(|p| probe.alive(p)) {
            rec.insert("status".into(), "dead".into());
            rec.insert(
                "status_message".into(),
                format!("Replaced by new session {}", &id[..id.len().min(8)]).into(),
            );
            rec.insert("last_activity".into(), t.into());
            let _ = store.write(Kind::Live, &old, &rec);
            let _ = store.log(
                &old,
                &format!(
                    "Session replaced by {id} (PID changed: {} -> {pid})",
                    old_pid.unwrap_or(0)
                ),
            );
        }
    }
}

/// Unregister the session. A named one is archived to `closed/` so it can be reopened, except
/// on `/clear`, which retires the id in place.
fn session_end(data: &Value, id: &str, store: &Store) -> Result<()> {
    let reason = match s(data, "reason") {
        "" => "other",
        r => r,
    };
    store.locked(|| store.end(id, reason != "clear"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::{put, scratch};

    thread_local! {
        /// Syncs the hooks of this test started.
        static SYNCS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// Tmux seat, this hook's claude pid, and the pids still running.
    struct Fake(Option<Tmux>, i64, Vec<i64>);
    impl Probe for Fake {
        fn tmux(&self) -> Option<Tmux> {
            self.0.clone()
        }
        fn branch(&self, _: &str) -> String {
            "main".into()
        }
        fn claude_pid(&self) -> i64 {
            self.1
        }
        fn alive(&self, pid: i64) -> bool {
            self.2.contains(&pid)
        }
        fn linked_worktree(&self, cwd: &str) -> bool {
            cwd.starts_with("/wt/")
        }
        fn task_of(&self, cwd: &str) -> Option<String> {
            cwd.strip_prefix("/wt/").map(str::to_string)
        }
        fn spawn_sync(&self) {
            SYNCS.with(|c| c.set(c.get() + 1));
        }
        fn agent_ids(&self, cwd: &str) -> Option<Vec<String>> {
            (cwd == "/home").then(|| vec!["ctx-9".into(), "ctx-1v.2".into()])
        }
    }

    fn pane(p: &str) -> Option<Tmux> {
        Some(Tmux {
            session: "w".into(),
            window: "1".into(),
            pane: p.into(),
            pane_id: format!("%{p}"),
        })
    }

    #[test]
    fn agent_warning_on_unlinked_home_agents() {
        let t = scratch("hook-agent");
        let st = &t.1;
        fire(
            st,
            "session-start",
            json!({"session_id":"h-1","cwd":"/home"}),
        );
        let call = |cwd: &str, tool: &str, desc: &str| {
            let v = json!({"session_id":"h-1","cwd":cwd,"tool_name":tool,
                "tool_input":{"description":desc}});
            run(
                "pre-tool-use",
                &v.to_string(),
                st,
                &Fake(pane("0"), 100, vec![]),
            )
            .unwrap()
        };
        let out = call("/home", "Agent", "pr-land repo #12").expect("warned");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert!(
            v["systemMessage"]
                .as_str()
                .unwrap()
                .contains("pr-land repo #12")
        );
        assert!(
            std::fs::read_to_string(st.log_path("h-1"))
                .unwrap()
                .contains("AGENT_UNLINKED: pr-land repo #12")
        );
        assert_eq!(
            get(st, "h-1")["last_tool"],
            "Agent",
            "the call is still recorded"
        );
        assert!(call("/home", "Agent", "[XY] ctx-1v.2 resume").is_none());
        assert!(
            call("/home", "Agent", "ctx-1v.2.8: build").is_some(),
            "a longer id is not it"
        );
        assert!(call("/home", "Bash", "no id").is_none());
        assert!(
            call("/wt/ctx-9-x", "Agent", "no id").is_none(),
            "in a task worktree"
        );
        assert!(
            call("/other", "Agent", "no id").is_none(),
            "context not opted in"
        );
    }

    #[test]
    fn turns_are_recorded_for_orchestrator_sessions_only() {
        let t = scratch("hook-turns");
        let st = &t.1;
        let tp = t.0.join("s.jsonl");
        let go = |id: &str, home: &str, extra: &str| {
            let tp = tp.to_string_lossy();
            fire(st, "session-start", json!({"session_id":id,"cwd":home}));
            // The cwd at prompt time is not the session's own directory.
            let p = json!({"session_id":id,"cwd":"/wt/x","transcript_path":tp,
                "agent_id":extra,"prompt":"[fermata ctx-1] hi"});
            fire(st, "user-prompt-submit", p.clone());
            let open = crate::turns::all(st).len();
            std::fs::write(
                tp.as_ref(),
                r#"{"type":"user","uuid":"u-1","promptId":"p","message":{"content":"[fermata ctx-1] hi"}}"#,
            )
            .unwrap();
            fire(st, "stop", p);
            (open, crate::turns::all(st))
        };
        assert_eq!(go("w-1", "/wt/ctx-1", "").1.len(), 0, "a worktree session");
        assert_eq!(go("a-1", "/home", "sub").1.len(), 0, "a subagent");
        let (open, all) = go("s-1", "/home", "");
        assert_eq!(open, 1);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].prompted, ["ctx-1"]);
        assert!(!all[0].is_open());
    }

    fn fire(st: &Store, ev: &str, v: Value) {
        run(ev, &v.to_string(), st, &Fake(pane("0"), 100, vec![])).unwrap();
    }

    fn get(st: &Store, id: &str) -> Record {
        st.read(Kind::Live, id).unwrap()
    }

    fn ask(st: &Store, cwd: &str) -> Vec<String> {
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"q-1","cwd":cwd,"tool_name":"AskUserQuestion",
                "tool_input":{"questions":[{"question":"Which way?","options":[
                    {"label":"Left (Recommended)","description":"shorter"},
                    {"label":"Right"}]}]}}),
        );
        prompts::open_ids(&get(st, "q-1"))
    }

    /// Move the open prompt back in time, so the next call is not a parallel one.
    fn age(st: &Store, id: &str) {
        st.update(Kind::Live, id, |r| {
            r["prompt"]["at"] = "2020-01-01T00:00:00Z".into()
        })
        .unwrap();
    }

    #[test]
    fn a_dismissed_dialog_is_cleared_and_only_its_own() {
        let t = scratch("hook-dismiss");
        let st = &t.1;
        fire(
            st,
            "session-start",
            json!({"session_id":"q-1","cwd":"/wt/a"}),
        );
        let open = |call: &str| {
            fire(
                st,
                "pre-tool-use",
                json!({"session_id":"q-1","cwd":"/wt/a","tool_name":"AskUserQuestion",
                    "tool_use_id":call,"tool_input":{"questions":[{"question":"Which?"}]}}),
            );
        };
        let done = |ev: &str, call: &str| {
            fire(
                st,
                ev,
                json!({"session_id":"q-1","tool_name":"AskUserQuestion","tool_use_id":call}),
            );
        };
        open("toolu_1");
        assert_eq!(get(st, "q-1")["prompt"]["tool_use_id"], "toolu_1");
        // Another call's result says nothing about this dialog.
        done("post-tool-use-failure", "toolu_0");
        assert_eq!(get(st, "q-1")["prompt_open"], "AskUserQuestion");
        done("post-tool-use-failure", "toolu_1");
        let r = get(st, "q-1");
        assert!(r["prompt"].is_null() && r["prompt_open"].is_null());
        assert_eq!(r["status"], "idle");
        // A plan dialog's answer clears it too.
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"q-1","tool_name":"ExitPlanMode","tool_use_id":"toolu_2",
                "tool_input":{"plan":"1. x"}}),
        );
        assert_eq!(get(st, "q-1")["prompt"]["kind"], "plan");
        fire(
            st,
            "post-tool-use",
            json!({"session_id":"q-1","tool_name":"ExitPlanMode","tool_use_id":"toolu_2"}),
        );
        let r = get(st, "q-1");
        assert!(r["prompt"].is_null());
        assert_eq!(r["status"], "working");
    }

    #[test]
    fn question_is_mirrored_and_cleared() {
        let t = scratch("hook-ask");
        let st = &t.1;
        let start = || {
            fire(
                st,
                "session-start",
                json!({"session_id":"q-1","cwd":"/wt/a"}),
            )
        };
        let call = |extra: Value| {
            let mut v = json!({"session_id":"q-1","cwd":"/wt/a","tool_name":"Bash"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            fire(st, "pre-tool-use", v);
        };
        let syncs = || SYNCS.with(|c| c.get());
        start();
        let ids = ask(st, "/wt/a");
        assert_eq!((ids.len(), syncs()), (1, 1));
        let r = get(st, "q-1");
        assert_eq!(r["prompt"]["text"], "Which way?");
        assert_eq!(r["prompt_open"], "AskUserQuestion");
        let ms = prompts::all(st);
        assert_eq!(
            (ms[0].id.as_str(), ms[0].task.as_str()),
            (ids[0].as_str(), "a")
        );
        assert_eq!(ms[0].options, ["Left (Recommended) — shorter", "Right"]);
        assert_eq!(ms[0].rec, Some(1));

        // Its own notification, a parallel call and another agent's call leave it open.
        fire(
            st,
            "notification",
            json!({"session_id":"q-1","notification_type":"permission_prompt","message":"m"}),
        );
        call(json!({}));
        age(st, "q-1");
        call(json!({"agent_id":"sub"}));
        let r = get(st, "q-1");
        assert_eq!(r["prompt_open"], "AskUserQuestion");
        assert_eq!(r["status"], "needs_permission");
        assert_eq!((r["tool_calls"].as_u64(), syncs()), (Some(3), 1));
        call(json!({}));
        assert!(get(st, "q-1")["prompt"].is_null(), "the session moved on");
        assert_eq!(syncs(), 2);

        // Answered in the pane: the answer is kept for the outcome.
        let ids = ask(st, "/wt/a");
        fire(
            st,
            "post-tool-use",
            json!({"session_id":"q-1","tool_name":"AskUserQuestion",
                "tool_response":{"answers":{"Which way?":"Left"}}}),
        );
        assert!(get(st, "q-1")["prompt"].is_null());
        let m = prompts::all(st).into_iter().find(|m| m.id == ids[0]);
        assert_eq!(m.unwrap().answer.as_deref(), Some("Left"));

        // Not a baton worktree, or no record: shown on the record only, or not at all.
        let n = prompts::all(st).len();
        assert!(ask(st, "/elsewhere").is_empty());
        assert_eq!(get(st, "q-1")["prompt"]["text"], "Which way?");
        st.remove(Kind::Live, "q-1");
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"q-1","cwd":"/wt/a","tool_name":"AskUserQuestion",
                "tool_input":{"questions":[{"question":"x","options":[]}]}}),
        );
        assert_eq!(prompts::all(st).len(), n);
    }

    #[test]
    fn permission_text_and_last_message() {
        let t = scratch("hook-perm");
        let st = &t.1;
        fire(st, "session-start", json!({"session_id":"p-1","cwd":"/w"}));
        fire(
            st,
            "permission-request",
            json!({"session_id":"p-1","tool_name":"Bash","tool_input":{"command":"make it"}}),
        );
        assert!(get(st, "p-1")["prompt"].is_null(), "not yet a dialog");
        fire(
            st,
            "notification",
            json!({"session_id":"p-1","notification_type":"permission_prompt",
                "message":"Claude needs your permission"}),
        );
        let r = get(st, "p-1");
        assert_eq!(r["prompt"]["kind"], "permission");
        assert_eq!(
            r["prompt"]["text"],
            "Claude needs your permission\nBash: make it"
        );
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"p-1","tool_name":"Bash"}),
        );
        assert!(get(st, "p-1")["prompt"].is_null());
        assert!(get(st, "p-1")["ask"].is_null());
        fire(
            st,
            "stop",
            json!({"session_id":"p-1","last_assistant_message":"Shall I?"}),
        );
        assert_eq!(get(st, "p-1")["last_message"], "Shall I?");
        assert!(prompts::all(st).is_empty());
    }

    #[test]
    fn lifecycle() {
        let t = scratch("hook-life");
        let st = &t.1;
        fire(
            st,
            "session-start",
            json!({"session_id":"s-1","cwd":"/w","transcript_path":"/t.jsonl"}),
        );
        let r = get(st, "s-1");
        assert_eq!(r["status"], "idle");
        assert_eq!(r["tmux_target"], "w:1.0");
        assert_eq!(r["tmux_pane_id"], "%0");
        assert_eq!(r["claude_pid"], 100);
        assert_eq!(r["transcript_path"], "/t.jsonl");

        fire(
            st,
            "user-prompt-submit",
            json!({"session_id":"s-1","prompt":"a\nb"}),
        );
        assert_eq!(get(st, "s-1")["last_prompt"], "a b");
        fire(st, "stop", json!({"session_id":"s-1"}));
        for msg in [
            "<agent-message from=\"lane\">done</agent-message>",
            "\n <task-notification>\n<task-id>x</task-id>",
            "[SYSTEM NOTIFICATION] build finished",
        ] {
            fire(
                st,
                "user-prompt-submit",
                json!({"session_id":"s-1","prompt":msg}),
            );
            let r = get(st, "s-1");
            assert_eq!(r["last_prompt"], "a b", "{msg}");
            assert_eq!(r["status"], "working", "{msg}");
        }
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash"}),
        );
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Read"}),
        );
        let r = get(st, "s-1");
        assert_eq!(
            (r["tool_calls"].as_u64(), r["last_tool"].as_str()),
            (Some(2), Some("Read"))
        );
        assert_eq!(r["status"], "working");

        fire(
            st,
            "notification",
            json!({"session_id":"s-1","notification_type":"permission_prompt","message":"Claude needs permission"}),
        );
        assert_eq!(get(st, "s-1")["status"], "needs_permission");
        fire(st, "subagent-stop", json!({"session_id":"s-1"}));
        assert_eq!(get(st, "s-1")["status"], "needs_permission");
        fire(st, "stop", json!({"session_id":"s-1"}));
        assert_eq!(get(st, "s-1")["status"], "idle");

        fire(
            st,
            "subagent-stop",
            json!({"session_id":"s-1","agent_type":"Explore","agent_id":"a1b2"}),
        );

        let log = std::fs::read_to_string(st.log_path("s-1")).unwrap();
        assert!(log.contains("PROMPT: a b") && log.contains("NOTIFICATION permission_prompt"));
        assert!(log.contains("AGENT_MESSAGE: <agent-message"));
        assert!(log.contains("AGENT_MESSAGE: [SYSTEM NOTIFICATION] build finished"));
        assert!(!log.contains("PROMPT: <agent-message"));
        assert!(log.contains("] SUBAGENT_STOP\n"), "{log}");
        assert!(log.contains("] STOP\n"), "{log}");
        assert!(
            log.contains("] SUBAGENT_STOP type=Explore id=a1b2\n"),
            "{log}"
        );

        fire(
            st,
            "session-end",
            json!({"session_id":"s-1","reason":"other"}),
        );
        assert!(st.read(Kind::Live, "s-1").is_none());
        assert!(
            st.read(Kind::Closed, "s-1").is_none(),
            "unnamed sessions are not archived"
        );
    }

    #[test]
    fn dialogs_open_and_close_and_prompts_mark_deliveries_received() {
        let t = scratch("hook-dialog");
        let st = &t.1;
        fire(st, "session-start", json!({"session_id":"s-9","cwd":"/w"}));
        let open = |st: &Store| get(st, "s-9")["prompt_open"].clone();
        let tool = |st: &Store, name: &str| {
            fire(
                st,
                "pre-tool-use",
                json!({"session_id":"s-9","tool_name":name}),
            )
        };
        tool(st, "AskUserQuestion");
        assert_eq!(open(st), "AskUserQuestion");
        // idle_prompt can fire while the dialog is still up; it must not clear it.
        fire(
            st,
            "notification",
            json!({"session_id":"s-9","notification_type":"idle_prompt","message":"waiting"}),
        );
        assert_eq!(open(st), "AskUserQuestion");
        age(st, "s-9");
        tool(st, "Bash");
        assert_eq!(open(st), Value::Null);
        fire(
            st,
            "notification",
            json!({"session_id":"s-9","notification_type":"permission_prompt","message":"x"}),
        );
        assert_eq!(open(st), "permission");
        fire(st, "stop", json!({"session_id":"s-9"}));
        assert_eq!(open(st), Value::Null);
        tool(st, "ExitPlanMode");

        let mut d = crate::delivery::Delivery::new(
            "c",
            "ctx-1",
            "yes",
            "[fermata ctx-1] yes",
            "orchestrator",
        );
        d.session_id = "s-9".into();
        d.state = crate::delivery::State::Delivered;
        d.sent_at = Some(now());
        crate::delivery::write(st, &d).unwrap();
        fire(
            st,
            "user-prompt-submit",
            json!({"session_id":"s-9","prompt":"[fermata ctx-1] yes"}),
        );
        assert_eq!(open(st), Value::Null);
        let d2 = crate::delivery::read(st, &d.id).unwrap();
        assert_eq!(d2.received_via.as_deref(), Some("hook"));
        let log = std::fs::read_to_string(st.log_path("s-9")).unwrap();
        assert!(
            log.contains(&format!("RECEIVED: delivery {}", d.id)),
            "{log}"
        );
    }

    #[test]
    fn named_session_closes_and_reopens() {
        let t = scratch("hook-named");
        let st = &t.1;
        fire(st, "session-start", json!({"session_id":"s-2","cwd":"/w"}));
        st.update(Kind::Live, "s-2", |r| {
            r.insert("description".into(), "keep me".into());
        })
        .unwrap();
        fire(
            st,
            "session-end",
            json!({"session_id":"s-2","reason":"clear"}),
        );
        assert!(
            st.read(Kind::Closed, "s-2").is_none(),
            "/clear does not archive"
        );

        fire(st, "session-start", json!({"session_id":"s-2","cwd":"/w"}));
        st.update(Kind::Live, "s-2", |r| {
            r.insert("description".into(), "keep me".into());
        })
        .unwrap();
        fire(
            st,
            "session-end",
            json!({"session_id":"s-2","reason":"logout"}),
        );
        assert_eq!(
            st.read(Kind::Closed, "s-2").unwrap()["description"],
            "keep me"
        );
        fire(st, "session-start", json!({"session_id":"s-2","cwd":"/w"}));
        assert_eq!(get(st, "s-2")["description"], "keep me");
        assert!(st.read(Kind::Closed, "s-2").is_none());
    }

    #[test]
    fn seat_retirement() {
        let t = scratch("hook-seat");
        let st = &t.1;
        let legacy = st.legacy.clone().unwrap();
        // Same process (`/clear`): removed, even from ccmon's dir.
        put(
            &legacy,
            Kind::Live,
            "old-1",
            json!({"session_id":"old-1","claude_pid":100,"tmux_target":"x:9.9"}),
        );
        // Same pane, other process (restart): marked dead.
        put(
            &st.root,
            Kind::Live,
            "old-2",
            json!({"session_id":"old-2","claude_pid":7,"tmux_target":"w:1.0"}),
        );
        // Unrelated non-tmux session: untouched.
        put(
            &st.root,
            Kind::Live,
            "old-3",
            json!({"session_id":"old-3","claude_pid":8,"tmux_target":""}),
        );
        fire(
            st,
            "session-start",
            json!({"session_id":"new-1","cwd":"/w"}),
        );
        assert!(st.read(Kind::Live, "old-1").is_none());
        assert_eq!(get(st, "old-2")["status"], "dead");
        assert!(get(st, "old-3").get("status").is_none());

        // Outside tmux an empty target matches nothing.
        run(
            "session-start",
            &json!({"session_id":"new-2"}).to_string(),
            st,
            &Fake(None, 55, vec![]),
        )
        .unwrap();
        assert!(get(st, "old-3").get("status").is_none());
    }

    /// A `claude` started from a live session's shell inherits its pane; the parent stays live.
    #[test]
    fn nested_claude_keeps_parent() {
        let t = scratch("hook-nested-claude");
        let st = &t.1;
        put(
            &st.root,
            Kind::Live,
            "parent",
            json!({"session_id":"parent","claude_pid":7,"tmux_target":"w:1.0","status":"working"}),
        );
        run(
            "session-start",
            &json!({"session_id":"child","cwd":"/w"}).to_string(),
            st,
            &Fake(pane("0"), 100, vec![7]),
        )
        .unwrap();
        assert_eq!(get(st, "parent")["status"], "working");
        assert_eq!(get(st, "child")["tmux_target"], "w:1.0");
    }

    #[test]
    fn real_probe_alive() {
        assert!(RealProbe.alive(std::process::id() as i64));
        assert!(!RealProbe.alive(0));
        assert!(!RealProbe.alive(-1));
        assert!(!RealProbe.alive(i64::MAX));
    }

    #[test]
    fn legacy_record_is_updated_and_moved() {
        let t = scratch("hook-legacy");
        let st = &t.1;
        let legacy = st.legacy.clone().unwrap();
        put(
            &legacy,
            Kind::Live,
            "l-1",
            json!({"session_id":"l-1","tool_calls":4,"description":"d"}),
        );
        fire(
            st,
            "pre-tool-use",
            json!({"session_id":"l-1","tool_name":"Edit","transcript_path":"/p"}),
        );
        let r = st.read(Kind::Live, "l-1").unwrap();
        assert_eq!(
            (r["tool_calls"].as_u64(), r["description"].as_str()),
            (Some(5), Some("d"))
        );
        assert_eq!(r["transcript_path"], "/p");
        assert!(st.root.join("sessions/l-1.json").exists());
        assert!(!legacy.join("sessions/l-1.json").exists());
    }

    #[test]
    fn no_record_and_bad_input() {
        let t = scratch("hook-none");
        let st = &t.1;
        fire(st, "stop", json!({"session_id":"ghost"}));
        assert!(
            st.read(Kind::Live, "ghost").is_none(),
            "updates never create records"
        );
        assert!(run("stop", "not json", st, &Fake(None, 1, vec![])).is_err());
        assert!(
            run(
                "stop",
                r#"{"session_id":"../etc"}"#,
                st,
                &Fake(None, 1, vec![])
            )
            .is_err()
        );
        assert!(run("bogus", r#"{"session_id":"a"}"#, st, &Fake(None, 1, vec![])).is_err());
    }

    #[test]
    fn notification_mapping() {
        assert_eq!(notification_status("idle_prompt", ""), Some("needs_input"));
        assert_eq!(
            notification_status("permissionprompt", ""),
            Some("needs_permission")
        );
        assert_eq!(notification_status("auth_success", ""), Some("working"));
        assert_eq!(
            notification_status("", "Which option do you prefer?"),
            Some("needs_input")
        );
        assert_eq!(notification_status("", "Done."), None);
        // ccmon's nested shape still works.
        let t = scratch("hook-nested");
        fire(&t.1, "session-start", json!({"session_id":"n-1"}));
        fire(
            &t.1,
            "notification",
            json!({"session_id":"n-1","notification":{"type":"idleprompt","message":"m"}}),
        );
        assert_eq!(get(&t.1, "n-1")["status"], "needs_input");
        assert_eq!(get(&t.1, "n-1")["status_message"], "m");
    }
}
