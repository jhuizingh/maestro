//! What a session's pane is asking, and the tracker decisions that mirror its questions.
//!
//! A session's open dialog is its state file's `waiting` (`state`). For a question in a task's
//! session, the engine writes one mirror file per question under `<store root>/prompts/`, and
//! `sync` brings the tracker in line with them, through baton's frontend command (`decide`,
//! `resolve`), reading the decisions back from the state files. See "Prompts" in DESIGN.md.
use crate::baton::{Frontend, NewDecision};
use crate::delivery;
use crate::log;
use crate::model::{Decision, DecisionStatus, JoinedTask, Prompt, Session};
use crate::store::{Store, now, parse_record};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

/// Prompt and question texts are cut to this many characters.
const TEXT_MAX: usize = 2000;
/// An ended mirror the tracker keeps refusing is dropped after this long.
const KEEP_DAYS: i64 = 14;
/// Who poses and resolves mirrored decisions.
pub const BY: &str = "session";

pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect::<String>() + "…"
}

/// One question of an `AskUserQuestion` call.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>,
    /// 1-based, when an option's label says "(Recommended)".
    pub rec: Option<usize>,
}

impl Question {
    /// A question as the session's `question` event gives it: its text and option labels.
    pub fn of(text: &str, labels: &[String]) -> Self {
        let options: Vec<String> = labels
            .iter()
            .map(|l| cut(l.trim(), TEXT_MAX))
            .filter(|l| !l.is_empty())
            .collect();
        let rec = options
            .iter()
            .position(|l| l.to_lowercase().contains("(recommended)"))
            .map(|i| i + 1);
        Question {
            text: cut(text.trim(), TEXT_MAX),
            options,
            rec,
        }
    }
}

/// A fresh decision id in the tracker's form (`d` + hex).
pub fn mint_id() -> String {
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    format!("d{:010x}", r & 0xff_ffff_ffff)
}

/// One mirrored question, kept until its decision is resolved.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mirror {
    /// The decision's id, minted by fermata.
    pub id: String,
    pub task: String,
    pub session_id: String,
    pub cwd: String,
    /// The session's context: whose tracker holds the task.
    pub context: String,
    /// The session's `waiting.since` when it asked: which dialog this is.
    pub since: String,
    pub question: String,
    pub options: Vec<String>,
    pub rec: Option<usize>,
    pub asked_at: String,
    /// The tracker has the decision.
    pub recorded: bool,
    /// The answer given in the pane, once the session's event log had it.
    pub answer: Option<String>,
    /// Why posing it was given up.
    pub gave_up: Option<String>,
}

fn dir(store: &Store) -> PathBuf {
    store.root.join("prompts")
}

fn path(store: &Store, id: &str) -> Result<PathBuf> {
    if !crate::store::valid_id(id) {
        bail!("bad decision id {id:?}");
    }
    Ok(dir(store).join(format!("{id}.json")))
}

fn write(store: &Store, m: &Mirror) -> Result<()> {
    let p = path(store, &m.id)?;
    std::fs::create_dir_all(dir(store))?;
    let tmp = p.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(m)? + "\n")?;
    std::fs::rename(&tmp, &p).context("write prompt mirror")?;
    Ok(())
}

pub fn read(store: &Store, id: &str) -> Option<Mirror> {
    let rec = parse_record(&std::fs::read_to_string(path(store, id).ok()?).ok()?)?;
    serde_json::from_value(Value::Object(rec)).ok()
}

/// Every mirror, oldest first.
pub fn all(store: &Store) -> Vec<Mirror> {
    let Ok(rd) = std::fs::read_dir(dir(store)) else {
        return vec![];
    };
    let mut v: Vec<Mirror> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| read(store, e.path().file_stem()?.to_str()?))
        .collect();
    v.sort_by(|a, b| a.asked_at.cmp(&b.asked_at).then(a.id.cmp(&b.id)));
    v
}

fn update(store: &Store, id: &str, f: impl FnOnce(&mut Mirror)) -> Result<()> {
    store.locked(|| {
        let Some(mut m) = read(store, id) else {
            return Ok(());
        };
        f(&mut m);
        write(store, &m)
    })?
}

fn remove(store: &Store, id: &str) {
    if let Ok(p) = path(store, id) {
        let _ = std::fs::remove_file(p);
    }
}

/// A session's questions asked at a time: text and option labels (`state::Index::questions_at`).
pub type QuestionsAt<'a> = dyn Fn(&str, &str) -> Vec<(String, Vec<String>)> + 'a;

/// Mirror the open questions of task sessions that have none yet: one decision per question
/// of each `AskUserQuestion` dialog. `questions` gives a session's questions at a time.
/// Returns whether any was written.
pub fn pose_open(store: &Store, sessions: &[Session], questions: &QuestionsAt) -> Result<bool> {
    let mut wrote = false;
    let have: Vec<(String, String)> = all(store)
        .into_iter()
        .map(|m| (m.session_id, m.since))
        .collect();
    for s in sessions {
        let Some(task) = s.leaf.as_deref().filter(|_| !s.closed) else {
            continue;
        };
        let Some(p) = s.prompt.as_ref() else { continue };
        if s.prompt_open.as_deref() != Some("AskUserQuestion")
            || p.at.is_empty()
            || have.contains(&(s.session_id.clone(), p.at.clone()))
        {
            continue;
        }
        let mut qs: Vec<Question> = questions(&s.session_id, &p.at)
            .iter()
            .map(|(t, o)| Question::of(t, o))
            .filter(|q| !q.text.is_empty())
            .collect();
        if qs.is_empty() {
            qs.push(Question::of(&p.text, &p.options));
        }
        let t = now();
        store.locked(|| -> Result<()> {
            for q in qs {
                write(
                    store,
                    &Mirror {
                        id: mint_id(),
                        task: task.into(),
                        session_id: s.session_id.clone(),
                        cwd: s.worktree.clone(),
                        context: s.context.clone(),
                        since: p.at.clone(),
                        question: q.text,
                        options: q.options,
                        rec: q.rec,
                        asked_at: t.clone(),
                        ..Default::default()
                    },
                )?;
            }
            Ok(())
        })??;
        wrote = true;
    }
    Ok(wrote)
}

/// The decisions that mirror the session's open dialog.
pub fn attach(sessions: &mut [Session], mirrors: &[Mirror]) {
    for s in sessions.iter_mut() {
        let Some(p) = s.prompt.as_mut() else { continue };
        p.decisions = mirrors
            .iter()
            .filter(|m| m.session_id == s.session_id && m.since == p.at)
            .map(|m| m.id.clone())
            .collect();
    }
}

/// An `answer` line from the session's log (`<question> → <answer>`): keep the answer on the
/// mirror of that question, and stop any reply still held for it.
pub fn answered(store: &Store, session_id: &str, text: &str) -> Result<()> {
    let mine: Vec<Mirror> = all(store)
        .into_iter()
        .filter(|m| m.session_id == session_id && m.answer.is_none())
        .collect();
    let mut ids = vec![];
    for m in &mine {
        let a = match text.split_once(" → ") {
            Some((q, a)) if cut(q.trim(), TEXT_MAX) == m.question => a.trim().to_string(),
            // One question, answered in a shape that names none: it is still its answer.
            _ if mine.len() == 1 && !text.contains(" → ") => text.trim().to_string(),
            _ => continue,
        };
        update(store, &m.id, |m| m.answer = Some(a))?;
        ids.push(m.id.clone());
    }
    let ours = |d: &delivery::Delivery| {
        d.state == delivery::State::Held && d.decision.as_ref().is_some_and(|x| ids.contains(x))
    };
    for d in delivery::all(store).into_iter().filter(ours) {
        delivery::update(store, &d.id, |d| {
            let held = ours(d);
            if held {
                d.state = delivery::State::NoteOnly;
                d.detail = "answered in the session".into();
            }
            held
        })?;
    }
    Ok(())
}

/// What a mirror's session file says now.
#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// No file: the session and its task are gone.
    Gone,
    /// The file is there but does not parse, so nothing is concluded.
    Unreadable,
    /// Ended or dead.
    Ended,
    /// Live, waiting on this dialog (`tool`, `since`), or on none.
    Live(Option<(String, String)>),
}

type Sessions<'a> = &'a dyn Fn(&Mirror) -> Seen;

/// The real `Seen`, from the state directory.
pub fn seen(m: &Mirror) -> Seen {
    use baton_state::read::{ReadError, snapshot};
    let Some(root) = crate::state::root() else {
        return Seen::Unreadable;
    };
    let p = crate::state::session_path(&root, &m.context, &m.session_id);
    match p.map(|p| snapshot::<baton_state::Session>(&p)) {
        None | Some(Err(ReadError::Missing)) => Seen::Gone,
        Some(Err(_)) => Seen::Unreadable,
        Some(Ok(s)) if s.status == "ended" || s.dead(baton_state::pid_alive) => Seen::Ended,
        Some(Ok(s)) => Seen::Live(s.waiting.map(|w| (w.tool.unwrap_or_default(), w.since))),
    }
}

/// Where a mirrored question stands, read from its session's state file.
#[derive(Debug, PartialEq)]
enum Standing {
    Open,
    Moved,
    Ended,
    /// The file is there but cannot be read, so nothing is concluded.
    Unknown,
}

fn standing(m: &Mirror, sessions: Sessions) -> Standing {
    match sessions(m) {
        Seen::Gone | Seen::Ended => Standing::Ended,
        Seen::Unreadable => Standing::Unknown,
        Seen::Live(Some((tool, since))) if tool == "AskUserQuestion" && since == m.since => {
            Standing::Open
        }
        Seen::Live(_) => Standing::Moved,
    }
}

fn unsupported(e: &anyhow::Error) -> bool {
    e.to_string().starts_with("unsupported verb")
}

/// The verb or the thing it names does not exist, so trying again changes nothing.
fn hopeless(e: &anyhow::Error) -> bool {
    unsupported(e) || e.to_string().starts_with("not found")
}

/// Where a mirror's writes go (its context's frontend command), and its task's decisions as
/// the state files show them (None: not read, or no task file).
pub struct Seams<'a> {
    pub frontend: &'a dyn Fn(&Mirror) -> Result<Arc<dyn Frontend>>,
    pub decisions: &'a dyn Fn(&Mirror) -> Option<Vec<Decision>>,
}

/// Bring the tracker in line with every mirror. Returns one line per change made.
pub fn sync(store: &Store, seams: &Seams, sessions: Sessions) -> Result<Vec<String>> {
    let mut out = vec![];
    for m in all(store) {
        match sync_one(store, &m, seams, sessions) {
            Ok(Some(l)) => out.push(l),
            Ok(None) => {}
            Err(e) => log::warn(format!("prompt decision {} on {}: {e:#}", m.id, m.task)),
        }
    }
    Ok(out)
}

fn sync_one(
    store: &Store,
    m: &Mirror,
    seams: &Seams,
    sessions: Sessions,
) -> Result<Option<String>> {
    let st = standing(m, sessions);
    // An answer is kept as its line is read, which may be after the wait ended: read again.
    let m = &read(store, &m.id).unwrap_or_else(|| m.clone());
    match st {
        Standing::Unknown => Ok(None),
        Standing::Open if m.recorded || m.gave_up.is_some() => Ok(None),
        Standing::Open => {
            let posed = (seams.frontend)(m)?.decide(
                &m.task,
                &NewDecision {
                    id: &m.id,
                    question: &m.question,
                    options: &m.options,
                    rec: m.rec,
                    by: BY,
                },
            );
            match posed {
                Ok(()) => {}
                // A try whose answer was lost: the id is ours, so the decision is too (baton says
                // `exists` and exits 0, which is already Ok).
                Err(e) if e.to_string().contains("already exists") => {}
                Err(e) if hopeless(&e) => {
                    update(store, &m.id, |m| m.gave_up = Some(format!("{e:#}")))?;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
            update(store, &m.id, |m| m.recorded = true)?;
            Ok(Some(format!("{}: posed {}", m.task, m.id)))
        }
        // It was never recorded. A try that did land but timed out is found below by asking.
        Standing::Moved | Standing::Ended if m.gave_up.is_some() => {
            remove(store, &m.id);
            Ok(None)
        }
        Standing::Moved | Standing::Ended => {
            let r = close(store, m, &st, seams);
            if r.is_err() && expired(m) {
                log::warn(format!("prompt decision {} on {}: gave up", m.id, m.task));
                remove(store, &m.id);
            }
            r
        }
    }
}

fn expired(m: &Mirror) -> bool {
    crate::util::parse_ts(&m.asked_at)
        .is_none_or(|t| (chrono::Utc::now() - t).num_days() >= KEEP_DAYS)
}

/// A reply that may still reach its session: held, or typed in too recently to have been seen.
fn in_flight(d: &delivery::Delivery) -> bool {
    use delivery::State::*;
    let sent = d.sent_at.as_deref().and_then(crate::util::parse_ts);
    let fresh = sent.is_some_and(|t| (chrono::Utc::now() - t).num_minutes() < 10);
    d.received_at.is_none() && (d.state == Held || (matches!(d.state, Delivered | Queued) && fresh))
}

/// Resolve the decision of a question that is no longer open in its pane.
fn close(store: &Store, m: &Mirror, st: &Standing, seams: &Seams) -> Result<Option<String>> {
    let trk = (seams.frontend)(m)?;
    let mut outcome = match (&m.answer, st) {
        (Some(a), _) if a.is_empty() => "answered in the session".to_string(),
        (Some(a), _) => format!("answered in the session: {a}"),
        (None, Standing::Ended) => "the session ended before it was answered".into(),
        (None, _) => "the session moved past the prompt".into(),
    };
    // An answer given elsewhere that has not reached anyone must not be resolved away. With no
    // decisions in the files to look at, it is resolved anyway: baton says if it is unknown.
    if (m.answer.is_none() || !m.recorded)
        && let Some(ds) = (seams.decisions)(m)
    {
        let Some(d) = ds.iter().find(|d| d.id.as_deref() == Some(&m.id)) else {
            // The write-through put every decision posed here in the file: never recorded.
            remove(store, &m.id);
            return Ok(None);
        };
        {
            if d.status == DecisionStatus::Resolved {
                remove(store, &m.id);
                return Ok(None);
            }
            if m.answer.is_none() && d.status == DecisionStatus::Answered {
                let mine: Vec<_> = delivery::all(store)
                    .into_iter()
                    .filter(|x| x.route == "session")
                    .filter(|x| x.decision.as_deref() == Some(&m.id))
                    .collect();
                if mine.iter().any(in_flight) {
                    return Ok(None);
                }
                if !mine.iter().any(|x| x.received_at.is_some()) {
                    // Waiting on the orchestrator now, like any answered decision.
                    remove(store, &m.id);
                    return Ok(None);
                }
                outcome = "answered, and the session received it".into();
            }
        }
    }
    match trk.resolve(&m.task, &m.id, &outcome, BY) {
        Ok(()) => {}
        Err(e) if hopeless(&e) => {
            remove(store, &m.id);
            return Ok(None);
        }
        Err(e) => return Err(e),
    }
    remove(store, &m.id);
    Ok(Some(format!("{}: resolved {} ({outcome})", m.task, m.id)))
}

/// `sync` against the real trackers, one run at a time. `wait` blocks for a running one (it may
/// have passed our mirror already); otherwise a running sync is left to it.
pub fn sync_real(store: &Store, wait: bool) -> Result<Vec<String>> {
    if all(store).is_empty() {
        return Ok(vec![]);
    }
    std::fs::create_dir_all(&store.root)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(store.root.join(".prompts.lock"))?;
    if wait {
        lock.lock()?;
    } else if lock.try_lock().is_err() {
        return Ok(vec![]);
    }
    let baton = crate::baton::locate_baton().context("baton not found")?;
    crate::baton::checked(&baton, false)?;
    let root = crate::state::root();
    sync(
        store,
        &Seams {
            // The session's own context: its state directory is that context's.
            frontend: &|m| {
                Ok(Arc::new(crate::baton::ShellFrontend::new(
                    &baton, &m.context,
                )))
            },
            decisions: &|m| crate::core::decisions_in_state(root.as_deref()?, &m.context, &m.task),
        },
        &seen,
    )
}

/// What the session is asking, as far as its record says.
fn shown(s: &Session) -> Option<Prompt> {
    if s.status == "dead" {
        return None;
    }
    let dialog = delivery::open_prompt(s);
    if let Some(p) = s.prompt.as_ref().filter(|p| !p.text.trim().is_empty()) {
        return Some(p.clone());
    }
    let msg = s.status_message.clone().unwrap_or_default();
    if let Some(d) = dialog {
        let kind = match s.prompt_open.as_deref() {
            Some("AskUserQuestion") => "question",
            Some("ExitPlanMode") => "plan",
            Some("elicitation") => "elicitation",
            _ => "permission",
        };
        let text = match msg.trim() {
            "" => format!("{d} is open in the pane"),
            m => m.to_string(),
        };
        return Some(Prompt {
            kind: kind.into(),
            text,
            ..Default::default()
        });
    }
    if !s.needs_input() {
        return None;
    }
    let mut text = match msg.trim() {
        "" => "The session is waiting for your input".to_string(),
        m => m.to_string(),
    };
    if let Some(l) = s.last_message.as_deref().filter(|l| !l.trim().is_empty()) {
        text = format!("{text}\n{}", l.trim());
    }
    Some(Prompt {
        kind: INPUT.into(),
        text,
        at: s.idle_since.clone().unwrap_or_default(),
        ..Default::default()
    })
}

/// A session waiting at its input line: not a dialog, so it can be typed to.
pub const INPUT: &str = "input";

/// What an idle session is waiting on, in one line: the task's newest standing note since the
/// session began, else its recap, else what its last message reads as. None when not idle.
pub fn waiting_on(s: &Session, notes: Option<&str>) -> Option<String> {
    if !s.is_idle() || delivery::open_prompt(s).is_some() {
        return None;
    }
    let since = s.session_start.as_deref();
    if let Some(n) = notes.and_then(|n| crate::notes::standing(n, since)) {
        return Some(cut(&n, LEAD_MAX));
    }
    if let Some(r) = s.recap.as_deref().map(crate::util::one_line) {
        return Some(cut(&r, LEAD_MAX));
    }
    let last = s.last_message.as_deref().map(str::trim).unwrap_or_default();
    (!last.is_empty()).then(|| {
        if asks(last) {
            "asked a question"
        } else {
            "finished, nothing pending"
        }
        .to_string()
    })
}

const LEAD_MAX: usize = 160;

/// Whether a message ends by asking: a question mark, or a numbered list of options.
fn asks(msg: &str) -> bool {
    let lines: Vec<&str> = msg
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let Some(last) = lines.last() else {
        return false;
    };
    let numbered = |l: &&&str| {
        let d = l.trim_start_matches(|c: char| c.is_ascii_digit());
        d.len() < l.len() && (d.starts_with(". ") || d.starts_with(") "))
    };
    last.ends_with('?') || lines.iter().rev().take(6).filter(numbered).count() >= 2
}

/// Put the session's open prompt among the task's decisions: mark the mirrored ones, and add a
/// row when nothing in the tracker stands for it. Safe to repeat; call when `session` changes.
pub fn apply(j: &mut JoinedTask) {
    j.decisions.retain(|d| !d.is_prompt_row());
    for d in &mut j.decisions {
        d.prompt = None;
    }
    let Some(s) = j.session.as_ref() else {
        return;
    };
    let Some(mut p) = shown(s) else {
        return;
    };
    // The generic notification says nothing about the task, so lead with what it waits on.
    if let Some(lead) = (p.kind == INPUT)
        .then(|| waiting_on(s, Some(&j.task.notes)))
        .flatten()
    {
        p.text = match s.last_message.as_deref().map(str::trim) {
            Some(l) if !l.is_empty() => format!("{lead}\n{l}"),
            _ => lead,
        };
    }
    let mut open = 0;
    for d in &mut j.decisions {
        if d.id.as_ref().is_some_and(|id| p.decisions.contains(id)) {
            d.prompt = Some(p.kind.clone());
            open += usize::from(d.is_open());
        }
    }
    let mirrored = !p.decisions.is_empty() && open == p.decisions.len();
    if mirrored || (p.kind == INPUT && j.open_decisions().next().is_some()) {
        return;
    }
    j.decisions.push(Decision {
        text: p.text,
        options: p.options,
        asked_at: Some(p.at).filter(|a| !a.is_empty()),
        prompt: Some(p.kind),
        ..Default::default()
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Write a mirror as it stands (tests elsewhere).
    pub fn put(st: &Store, m: &Mirror) {
        write(st, m).unwrap();
    }
    use crate::core::tests::jt;
    use crate::store::tests::scratch;
    use anyhow::anyhow;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Trk {
        calls: Mutex<Vec<String>>,
        /// The error each write fails with.
        fail: Mutex<Option<String>>,
        decisions: Mutex<Vec<Decision>>,
    }

    impl Trk {
        fn result(&self) -> Result<()> {
            match &*self.fail.lock().unwrap() {
                Some(e) => Err(anyhow!("{e}")),
                None => Ok(()),
            }
        }
        fn fail(&self, e: Option<&str>) {
            *self.fail.lock().unwrap() = e.map(String::from);
        }
        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
        fn set(&self, id: &str, status: DecisionStatus) {
            *self.decisions.lock().unwrap() = vec![Decision {
                id: Some(id.into()),
                status,
                ..Default::default()
            }];
        }
    }

    impl Frontend for Trk {
        fn note(&self, _: &str, _: &str) -> Result<()> {
            panic!("sync writes no notes")
        }
        fn reply(&self, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
            panic!("sync writes no replies")
        }
        fn decide(&self, id: &str, d: &NewDecision) -> Result<()> {
            let c = format!("decide {id} {} {} {:?}", d.id, d.question, d.rec);
            self.calls.lock().unwrap().push(c);
            self.result()
        }
        fn resolve(&self, id: &str, did: &str, outcome: &str, by: &str) -> Result<()> {
            let c = format!("resolve {id} {did} {outcome} ({by})");
            self.calls.lock().unwrap().push(c);
            self.result()
        }
    }

    /// The session as the mirror's sync sees it.
    struct World(Mutex<Seen>);

    impl World {
        fn new() -> Self {
            World(Mutex::new(Seen::Gone))
        }
        fn set(&self, s: Seen) {
            *self.0.lock().unwrap() = s;
        }
        fn open(&self) {
            self.set(Seen::Live(Some(("AskUserQuestion".into(), SINCE.into()))));
        }
        fn moved(&self) {
            self.set(Seen::Live(None));
        }
    }

    const SINCE: &str = "2026-12-04T10:00:00Z";

    fn asking(task: Option<&str>) -> Session {
        Session {
            session_id: "s-1".into(),
            context: "c".into(),
            leaf: task.map(str::to_string),
            worktree: "/wt".into(),
            prompt_open: Some("AskUserQuestion".into()),
            prompt: Some(Prompt {
                kind: "question".into(),
                text: "Which?".into(),
                options: vec!["a".into(), "b (Recommended)".into()],
                at: SINCE.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Mirror the one question of `s-1`; its id.
    fn pose_one(st: &Store) -> String {
        let none = |_: &str, _: &str| vec![];
        assert!(pose_open(st, &[asking(Some("t-1"))], &none).unwrap());
        all(st).pop().unwrap().id
    }

    fn run(st: &Store, t: &Arc<Trk>, w: &World) -> Vec<String> {
        let seams = Seams {
            frontend: &|_| Ok(t.clone() as Arc<dyn Frontend>),
            decisions: &|_| Some(t.decisions.lock().unwrap().clone()),
        };
        sync(st, &seams, &|_| w.0.lock().unwrap().clone()).unwrap();
        t.calls()
    }

    #[test]
    fn pose_open_mirrors_task_questions_once() {
        let sc = scratch("prompts-pose");
        let st = &sc.1;
        let qs = |sid: &str, at: &str| {
            assert_eq!((sid, at), ("s-1", SINCE));
            vec![
                ("One?".to_string(), vec!["x".to_string()]),
                ("Two?".to_string(), vec![]),
            ]
        };
        let none = |_: &str, _: &str| vec![];
        assert!(
            !pose_open(st, &[asking(None)], &none).unwrap(),
            "home: not mirrored"
        );
        assert!(pose_open(st, &[asking(Some("t-1"))], &qs).unwrap());
        assert!(!pose_open(st, &[asking(Some("t-1"))], &qs).unwrap(), "once");
        let m = all(st);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].context.as_str(), m[0].since.as_str()), ("c", SINCE));
        let mut ss = vec![asking(Some("t-1"))];
        attach(&mut ss, &m);
        assert_eq!(ss[0].prompt.as_ref().unwrap().decisions.len(), 2);
        let q = Question::of(
            " Which? ",
            &["a".into(), "b (Recommended)".into(), " ".into()],
        );
        assert_eq!(
            (q.text.as_str(), q.options.len(), q.rec),
            ("Which?", 2, Some(2))
        );
    }

    #[test]
    fn sync_poses_once_and_resolves_when_moved_past() {
        let sc = scratch("prompts-sync");
        let (st, t, w) = (&sc.1, Arc::new(Trk::default()), World::new());
        w.open();
        let d = pose_one(st);
        t.fail(Some("tracker decide: lock timeout"));
        assert_eq!(run(st, &t, &w).len(), 1, "tried");
        t.fail(Some(&format!(
            "tracker: decide: decision {d} already exists"
        )));
        assert_eq!(run(st, &t, &w), [format!("decide t-1 {d} Which? Some(2)")]);
        t.fail(None);
        assert!(run(st, &t, &w).is_empty(), "recorded, still open");
        w.moved();
        t.set(&d, DecisionStatus::Open);
        t.fail(Some("tracker: down"));
        assert_eq!(run(st, &t, &w).len(), 1);
        assert_eq!(all(st).len(), 1, "retried later");
        t.fail(None);
        assert_eq!(
            run(st, &t, &w),
            [format!(
                "resolve t-1 {d} the session moved past the prompt (session)"
            )]
        );
        assert!(all(st).is_empty());
        // Another dialog in the same session is not this one.
        w.open();
        let d = pose_one(st);
        run(st, &t, &w);
        t.set(&d, DecisionStatus::Open);
        w.set(Seen::Live(Some(("AskUserQuestion".into(), "later".into()))));
        assert!(run(st, &t, &w)[0].contains("moved past"));
    }

    #[test]
    fn sync_outcomes() {
        let sc = scratch("prompts-outcomes");
        let (st, t, w) = (&sc.1, Arc::new(Trk::default()), World::new());
        let recorded = || {
            w.open();
            let d = pose_one(st);
            run(st, &t, &w);
            d
        };
        // Answered in the pane.
        recorded();
        answered(st, "s-1", "Which? → a, b").unwrap();
        w.moved();
        assert!(run(st, &t, &w)[0].contains("answered in the session: a, b"));
        // The session ended, or is gone.
        let d = recorded();
        t.set(&d, DecisionStatus::Open);
        w.set(Seen::Ended);
        assert!(run(st, &t, &w)[0].contains("session ended"));
        let d = recorded();
        t.set(&d, DecisionStatus::Open);
        w.set(Seen::Gone);
        assert!(run(st, &t, &w)[0].contains("session ended"));
        // Answered elsewhere: the orchestrator's to resolve.
        let d = recorded();
        t.set(&d, DecisionStatus::Answered);
        w.set(Seen::Gone);
        assert!(run(st, &t, &w).is_empty() && all(st).is_empty());
        // Unless the session got it, and not while it may still get it.
        let d = recorded();
        t.set(&d, DecisionStatus::Answered);
        w.moved();
        let mut x = delivery::Delivery::new("c", "t-1", "a", "a", "session");
        x.decision = Some(d.clone());
        x.state = delivery::State::Held;
        delivery::write(st, &x).unwrap();
        assert!(run(st, &t, &w).is_empty());
        assert_eq!(all(st).len(), 1);
        x.state = delivery::State::Delivered;
        x.received_at = Some(now());
        delivery::write(st, &x).unwrap();
        assert!(run(st, &t, &w)[0].contains("the session received it"));
        // An unreadable file concludes nothing.
        recorded();
        w.set(Seen::Unreadable);
        assert!(run(st, &t, &w).is_empty());
        assert_eq!(all(st).len(), 1);
    }

    #[test]
    fn sync_drops_what_was_never_recorded() {
        let sc = scratch("prompts-never");
        let (st, t, w) = (&sc.1, Arc::new(Trk::default()), World::new());
        w.open();
        pose_one(st);
        w.moved();
        assert!(run(st, &t, &w).is_empty() && all(st).is_empty());
        // A backend without the verb is asked once.
        w.open();
        pose_one(st);
        t.fail(Some("unsupported verb: decide"));
        assert_eq!(run(st, &t, &w).len(), 1);
        assert!(run(st, &t, &w).is_empty());
        w.moved();
        assert!(run(st, &t, &w).is_empty() && all(st).is_empty());
    }

    #[test]
    fn answering_in_the_pane_stops_a_held_reply() {
        let sc = scratch("prompts-held");
        let st = &sc.1;
        let d = pose_one(st);
        let mut x = delivery::Delivery::new("c", "t-1", "a", "a", "session");
        x.decision = Some(d);
        x.state = delivery::State::Held;
        delivery::write(st, &x).unwrap();
        answered(st, "other", "Which? → a").unwrap();
        assert_eq!(delivery::all(st)[0].state, delivery::State::Held);
        answered(st, "s-1", "odd").unwrap();
        assert_eq!(delivery::all(st)[0].state, delivery::State::NoteOnly);
        assert_eq!(all(st)[0].answer.as_deref(), Some("odd"));
    }

    #[test]
    fn reads_odd_input() {
        let id = mint_id();
        assert!(id.len() == 11 && id[1..].bytes().all(|b| b.is_ascii_hexdigit()));
        // A prompt of a shape fermata does not know never loses the session.
        let s: Session =
            serde_json::from_value(json!({"session_id":"s","prompt":"?","last_message":4}))
                .unwrap();
        assert_eq!((s.prompt, s.last_message), (None, None));
    }

    fn session(v: Value) -> Option<Session> {
        Some(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn apply_shows_the_open_prompt_once() {
        let mut j = jt("t-1");
        const D: &str = "d0123456789";
        j.session = session(json!({"session_id":"s","status":"working",
            "prompt_open":"AskUserQuestion",
            "prompt":{"kind":"question","text":"Which?","options":["a"],"decisions":[D]}}));
        apply(&mut j);
        apply(&mut j);
        assert_eq!(j.decisions.len(), 1, "not in the tracker yet");
        assert!(j.decisions[0].pane_only() && j.decisions[0].is_open());
        j.decisions.push(Decision {
            id: Some(D.into()),
            ..Default::default()
        });
        apply(&mut j);
        assert_eq!(j.decisions.len(), 1, "the decision stands for it");
        assert_eq!(j.decisions[0].prompt.as_deref(), Some("question"));
        assert!(!j.decisions[0].pane_only());
        // Answered in fermata, but the dialog is still up.
        j.decisions[0].status = DecisionStatus::Answered;
        apply(&mut j);
        assert_eq!(j.decisions.len(), 2);
        j.session = session(json!({"session_id":"s","status":"working"}));
        apply(&mut j);
        assert_eq!(
            (j.decisions.len(), j.decisions[0].prompt.clone()),
            (1, None)
        );
    }

    #[test]
    fn apply_shows_waits() {
        let mut j = jt("t-1");
        j.session = session(json!({"session_id":"s","status":"needs_input",
            "status_message":"Claude is waiting","last_message":"Shall I?"}));
        apply(&mut j);
        assert_eq!(j.decisions[0].text, "asked a question\nShall I?");
        assert!(!j.decisions[0].pane_only(), "can be typed to");
        j.decisions.push(Decision {
            id: Some("d1".into()),
            ..Default::default()
        });
        apply(&mut j);
        assert_eq!(j.decisions.len(), 1, "another decision covers the wait");
        // A record from before `prompt` was kept.
        j.session = session(json!({"session_id":"s","status":"needs_permission",
            "status_message":"may I"}));
        apply(&mut j);
        assert_eq!(j.decisions.len(), 2);
        assert_eq!(j.decisions[1].text, "may I");
        j.session.as_mut().unwrap().status = "dead".into();
        apply(&mut j);
        assert_eq!(j.decisions.len(), 1);
    }

    /// The idle line leads with what the task waits on, never the generic notification.
    #[test]
    fn idle_text_leads_with_what_it_waits_on() {
        let idle = |extra: Value| {
            let mut v = json!({"session_id":"s","status":"needs_input",
                "session_start":"2026-11-25T08:00:00Z",
                "status_message":"Claude is waiting for your input"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            session(v)
        };
        let text = |j: &mut JoinedTask| {
            apply(j);
            j.decisions.last().map(|d| d.text.clone())
        };
        let mut j = jt("t-1");
        j.session = idle(json!({}));
        assert_eq!(
            text(&mut j).as_deref(),
            Some("Claude is waiting for your input")
        );
        j.session = idle(json!({"last_message":"Opened PR 4. Done."}));
        assert_eq!(
            text(&mut j).as_deref(),
            Some("finished, nothing pending\nOpened PR 4. Done.")
        );
        j.session = idle(json!({"last_message":"Options:\n1. revert\n2. hand over"}));
        assert!(text(&mut j).unwrap().starts_with("asked a question\n"));
        j.session.as_mut().unwrap().recap = Some("Fixed the\nparser.".into());
        assert!(text(&mut j).unwrap().starts_with("Fixed the parser.\n"));
        j.task.notes = "WAITING (2026-11-24): stale\n\
                        WAITING (2026-11-25T09:00Z): revert commit X or hand the branch over"
            .into();
        assert!(
            text(&mut j)
                .unwrap()
                .starts_with("waiting on: revert commit X or hand the branch over\n")
        );
        let s = j.session.clone().unwrap();
        assert_eq!(
            waiting_on(&s, Some(&j.task.notes)).as_deref(),
            Some("waiting on: revert commit X or hand the branch over")
        );
        let working = Session {
            status: "working".into(),
            ..s.clone()
        };
        assert_eq!(waiting_on(&working, Some(&j.task.notes)), None);
        let dialog = Session {
            prompt_open: Some("permission".into()),
            ..s
        };
        assert_eq!(waiting_on(&dialog, None), None);
    }
}
