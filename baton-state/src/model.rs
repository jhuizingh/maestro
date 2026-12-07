//! The files' shapes (state.md, "tasks/", "sessions/", "events/").
//!
//! Every struct keeps the fields it doesn't know in `extra`, so a write by this version never
//! drops a field a newer writer of the same schema added.

use crate::observed::{BranchEntry, Decision, Observed, Review, TrackerTask};
use crate::text;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The newest activity of any kind on a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub at: String,
    /// Short text: `tool: Bash`, `prompt`, `pr: opened #91`.
    pub what: String,
    /// As in events: `hook:<agent>`, `skill:<name>` or `refresh`.
    pub source: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The derived workflow state's envelope (state.md, "workflow"). Its contents belong to the
/// workflow state model; `inputs` and `observed_at` are passed through as they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub phase: String,
    pub ball: String,
    #[serde(default)]
    pub who: Vec<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub inputs: Value,
    #[serde(default)]
    pub observed_at: Value,
    pub derived_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Workflow {
    /// The part a `transition` event records: `{phase, ball, who, flags}`.
    pub fn position(&self) -> Value {
        serde_json::json!({"phase": self.phase, "ball": self.ball, "who": self.who, "flags": self.flags})
    }
}

/// `tasks/<leaf>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub schema: u32,
    pub leaf: String,
    pub context: String,
    /// `task` or `review`.
    pub kind: String,
    /// The `agent.type` that owns the worktree; none without local work.
    pub agent: Option<String>,
    pub repo: Option<String>,
    pub branch: Option<String>,
    /// Set means the task has local work on this machine.
    pub worktree: Option<String>,
    /// The task as the tracker holds it; none until observed.
    pub tracker: Option<TrackerTask>,
    pub decisions: Option<Observed<Decision>>,
    pub branches: Option<Observed<BranchEntry>>,
    /// A review task's verdict (`pr-review` tasks only); none until observed. *Optional*.
    #[serde(default)]
    pub review: Option<Review>,
    pub last_prompt: Option<String>,
    pub last_message: Option<String>,
    pub last_tool: Option<String>,
    pub last_activity: Activity,
    pub workflow: Option<Workflow>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Task {
    /// A new task file's content, before its first write fills in what the writer knows.
    pub fn new(leaf: &str, context: &str, at: &str, source: &str) -> Self {
        Task {
            schema: crate::SCHEMA,
            leaf: leaf.into(),
            context: context.into(),
            kind: "task".into(),
            agent: None,
            repo: None,
            branch: None,
            worktree: None,
            tracker: None,
            decisions: None,
            branches: None,
            review: None,
            last_prompt: None,
            last_message: None,
            last_tool: None,
            last_activity: Activity {
                at: at.into(),
                what: "created".into(),
                source: source.into(),
                extra: Map::new(),
            },
            workflow: None,
            created_at: at.into(),
            updated_at: at.into(),
            extra: Map::new(),
        }
    }

    pub fn set_last_prompt(&mut self, s: Option<&str>) {
        set_text(
            &mut self.last_prompt,
            &mut self.extra,
            "last_prompt",
            s,
            false,
        );
    }

    /// Keeps the end of the message: that is what a reader shows.
    pub fn set_last_message(&mut self, s: Option<&str>) {
        set_text(
            &mut self.last_message,
            &mut self.extra,
            "last_message",
            s,
            true,
        );
    }
}

/// Where a session runs in tmux.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Tmux {
    pub session: String,
    pub window: String,
    pub pane: String,
    /// `%N`, stable for the pane's life.
    pub pane_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a session is waiting on while it is `needs_input` or `needs_permission`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    /// `question`, `permission` or `dialog`.
    pub kind: String,
    pub text: String,
    pub since: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Waiting {
    pub fn new(kind: &str, text: &str, since: &str) -> Self {
        let (t, cut) = text::cap(text);
        let mut extra = Map::new();
        text::flag(&mut extra, "text", cut);
        Waiting {
            kind: kind.into(),
            text: t,
            since: since.into(),
            decision: None,
            options: None,
            tool: None,
            extra,
        }
    }
}

/// `sessions/<session>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub schema: u32,
    pub session_id: String,
    pub agent: String,
    /// `home` or `worker`.
    pub role: String,
    pub leaf: Option<String>,
    pub context: String,
    pub pid: Option<i64>,
    pub launch_dir: String,
    pub cwd: String,
    pub branch: Option<String>,
    pub tmux: Option<Tmux>,
    /// `idle`, `working`, `needs_input`, `needs_permission`, `ended`.
    pub status: String,
    pub waiting: Option<Waiting>,
    pub last_prompt: Option<String>,
    pub last_message: Option<String>,
    pub last_tool: Option<String>,
    pub tool_calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<Value>,
    pub started_at: String,
    pub idle_since: Option<String>,
    pub ended_at: Option<String>,
    /// When the running (or last) turn began: its prompt. *Optional*.
    #[serde(default)]
    pub turn_started_at: Option<String>,
    /// A worker's, at a turn end: whether its task's declared state was written during that turn
    /// (`current`), only before it (`stale`), or never (`none`). Null while a turn runs and for a
    /// home session. *Optional*.
    #[serde(default)]
    pub declared_state: Option<String>,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Session {
    pub fn new(session_id: &str, context: &str, at: &str) -> Self {
        Session {
            schema: crate::SCHEMA,
            session_id: session_id.into(),
            agent: String::new(),
            role: "home".into(),
            leaf: None,
            context: context.into(),
            pid: None,
            launch_dir: String::new(),
            cwd: String::new(),
            branch: None,
            tmux: None,
            status: "idle".into(),
            waiting: None,
            last_prompt: None,
            last_message: None,
            last_tool: None,
            tool_calls: 0,
            transcript: None,
            started_at: at.into(),
            idle_since: Some(at.into()),
            ended_at: None,
            turn_started_at: None,
            declared_state: None,
            updated_at: at.into(),
            extra: Map::new(),
        }
    }

    pub fn set_last_prompt(&mut self, s: Option<&str>) {
        set_text(
            &mut self.last_prompt,
            &mut self.extra,
            "last_prompt",
            s,
            false,
        );
    }

    pub fn set_last_message(&mut self, s: Option<&str>) {
        set_text(
            &mut self.last_message,
            &mut self.extra,
            "last_message",
            s,
            true,
        );
    }

    /// Dead: the pid is set and gone, and the session didn't end normally. Never written; a
    /// reader derives it.
    pub fn dead(&self, alive: impl Fn(i64) -> bool) -> bool {
        self.status != "ended" && self.pid.is_some_and(|p| !alive(p))
    }
}

fn set_text(
    field: &mut Option<String>,
    extra: &mut Map<String, Value>,
    name: &str,
    s: Option<&str>,
    keep_end: bool,
) {
    let (v, cut) = match s {
        Some(s) if keep_end => {
            let (t, c) = text::tail(s);
            (Some(t), c)
        }
        Some(s) => {
            let (t, c) = text::cap(s);
            (Some(t), c)
        }
        None => (None, false),
    };
    *field = v;
    text::flag(extra, name, cut);
}

/// One line of an event log. `kind` decides which of `fields` are there; [`Body`] is the typed
/// view of the kinds this version knows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub schema: u32,
    pub kind: String,
    pub at: String,
    pub source: String,
    pub session_id: Option<String>,
    pub leaf: Option<String>,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// The event kinds of schema 2, with their own fields (state.md, the kinds table).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Body {
    SessionStart {
        role: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resumed: Option<bool>,
    },
    SessionEnd {
        reason: Option<String>,
    },
    Prompt {
        text: String,
        /// `person`, `reader`, `agent` or `unknown`.
        from: String,
    },
    TurnEnd {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_calls: Option<u64>,
    },
    Question {
        text: String,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
    },
    Answer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<String>,
        from: String,
    },
    Permission {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resource: Option<String>,
    },
    WorkerStart {
        worker_id: String,
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_type: Option<String>,
    },
    WorkerStop {
        worker_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<String>,
    },
    Lifecycle {
        step: String,
        detail: String,
    },
    Transition {
        from: Value,
        to: Value,
        cause: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurred_at: Option<String>,
    },
}

/// Text fields capped when an event is built.
const EVENT_TEXT: &[&str] = &["text", "message", "report", "description", "detail"];

impl Event {
    pub fn new(
        body: Body,
        at: &str,
        source: &str,
        session_id: Option<&str>,
        leaf: Option<&str>,
    ) -> Self {
        let Ok(Value::Object(mut fields)) = serde_json::to_value(&body) else {
            unreachable!("an internally tagged enum serializes to an object")
        };
        let kind = match fields.remove("kind") {
            Some(Value::String(k)) => k,
            _ => unreachable!("tagged with kind"),
        };
        text::cap_fields(&mut fields, EVENT_TEXT);
        Event {
            schema: crate::SCHEMA,
            kind,
            at: at.into(),
            source: source.into(),
            session_id: session_id.map(str::to_string),
            leaf: leaf.map(str::to_string),
            fields,
        }
    }

    /// The typed view; `None` for a kind this version doesn't know (a reader skips it) or a line
    /// missing a field its kind requires.
    pub fn body(&self) -> Option<Body> {
        let mut m = self.fields.clone();
        m.insert("kind".into(), Value::String(self.kind.clone()));
        serde_json::from_value(Value::Object(m)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_round_trips_and_keeps_unknown_fields() {
        let mut t = Task::new("wk-1", "work", "2026-12-03T18:10:00Z", "skill:start");
        t.extra.insert("future".into(), json!({"x": 1}));
        let v = serde_json::to_value(&t).unwrap();
        for k in [
            "schema",
            "leaf",
            "context",
            "kind",
            "agent",
            "repo",
            "branch",
            "worktree",
            "tracker",
            "decisions",
            "branches",
            "last_prompt",
            "last_message",
            "last_tool",
            "last_activity",
            "workflow",
            "created_at",
            "updated_at",
        ] {
            assert!(v.get(k).is_some(), "{k} is always present");
        }
        let back: Task = serde_json::from_value(v).unwrap();
        assert_eq!(back, t);
        assert_eq!(back.extra["future"]["x"], 1);
    }

    #[test]
    fn session_matches_the_contract_example() {
        let v = json!({
          "schema": 2, "session_id": "9a1c", "agent": "claude-code", "role": "worker",
          "leaf": "wk-12.3", "context": "work", "pid": 41234, "launch_dir": "/w", "cwd": "/w",
          "branch": "b", "tmux": {"session": "s", "window": "0", "pane": "0", "pane_id": "%17"},
          "status": "needs_input",
          "waiting": {"kind": "question", "text": "Which layout?", "since": "2026-12-03T20:10:00Z"},
          "last_prompt": "p", "last_message": "m", "last_tool": "Bash", "tool_calls": 57,
          "transcript": {"format": "claude-code-jsonl", "path": "/t.jsonl"},
          "started_at": "2026-12-03T18:10:04Z", "idle_since": null, "ended_at": null,
          "turn_started_at": "2026-12-03T20:02:11Z", "declared_state": null,
          "updated_at": "2026-12-03T20:10:00Z"
        });
        let s: Session = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(s.tmux.as_ref().unwrap().pane_id, "%17");
        assert_eq!(serde_json::to_value(&s).unwrap(), v);
        // A file from before the turn fields reads with them null.
        let mut old = v.clone();
        let m = old.as_object_mut().unwrap();
        m.remove("turn_started_at");
        m.remove("declared_state");
        let o: Session = serde_json::from_value(old).unwrap();
        assert_eq!((o.turn_started_at, o.declared_state), (None, None));
        assert!(s.dead(|_| false));
        assert!(!s.dead(|_| true));
    }

    #[test]
    fn long_text_is_capped_and_flagged() {
        let mut t = Task::new("l", "c", "2026-12-03T18:10:00Z", "x");
        let long = format!("start{}end", "x".repeat(text::CAP));
        t.set_last_message(Some(&long));
        assert!(t.last_message.as_ref().unwrap().ends_with("end"));
        assert_eq!(t.extra["last_message_truncated"], true);
        t.set_last_message(Some("short"));
        assert!(!t.extra.contains_key("last_message_truncated"));
        t.set_last_prompt(Some(&long));
        assert!(t.last_prompt.as_ref().unwrap().starts_with("start"));
    }

    #[test]
    fn events_build_and_parse() {
        let e = Event::new(
            Body::Prompt {
                text: "hi".into(),
                from: "person".into(),
            },
            "2026-12-03T18:10:00Z",
            "hook:claude-code",
            Some("s1"),
            Some("wk-1"),
        );
        let line = serde_json::to_string(&e).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["kind"], "prompt");
        assert_eq!(v["text"], "hi");
        assert_eq!(v["schema"], crate::SCHEMA);
        let back: Event = serde_json::from_str(&line).unwrap();
        assert_eq!(
            back.body(),
            Some(Body::Prompt {
                text: "hi".into(),
                from: "person".into()
            })
        );

        let e = Event::new(
            Body::SessionEnd { reason: None },
            "2026-12-03T18:10:00Z",
            "hook:claude-code",
            None,
            None,
        );
        let v = serde_json::to_value(&e).unwrap();
        assert!(
            v.get("reason").is_some_and(Value::is_null),
            "reason is always present"
        );
        assert!(v["leaf"].is_null() && v["session_id"].is_null());

        let unknown: Event = serde_json::from_value(json!({"schema": 2, "kind": "later",
            "at": "t", "source": "s", "session_id": null, "leaf": null, "x": 1}))
        .unwrap();
        assert!(unknown.body().is_none());
    }

    #[test]
    fn event_text_is_capped() {
        let e = Event::new(
            Body::TurnEnd {
                message: "m".repeat(text::CAP + 1),
                tool_calls: None,
            },
            "t",
            "s",
            None,
            None,
        );
        assert_eq!(e.fields["message"].as_str().unwrap().len(), text::CAP);
        assert_eq!(e.fields["message_truncated"], true);
        assert!(!e.fields.contains_key("tool_calls"));
    }
}
