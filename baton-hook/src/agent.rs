//! The per-agent decoders and emitters: the one place that knows how each agent shapes a hook's
//! payload and its output. kiro's shapes are from docs/kiro-agent-plan.md, Appendix A.

use crate::Outcome;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Kiro,
}

/// A shell command the agent is about to run.
pub struct ShellCall {
    pub command: String,
    /// Where it starts; empty when the payload doesn't say.
    pub cwd: String,
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

impl Agent {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude-code" => Some(Agent::ClaudeCode),
            "kiro" => Some(Agent::Kiro),
            _ => None,
        }
    }

    /// The `agent.type` name, as written into state files and event sources.
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Kiro => "kiro",
        }
    }

    fn shell_tool(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Bash",
            Agent::Kiro => "execute_bash",
        }
    }

    /// The shell call in a PreToolUse payload; `None` for any other tool or an unreadable payload.
    pub fn shell_call(self, payload: &Value) -> Option<ShellCall> {
        if str_at(payload, &["tool_name"]) != Some(self.shell_tool()) {
            return None;
        }
        let command = str_at(payload, &["tool_input", "command"]).filter(|c| !c.is_empty())?;
        // kiro's shell tool can name its own starting directory.
        let cwd = match self {
            Agent::Kiro => str_at(payload, &["tool_input", "cwd"]).filter(|c| !c.is_empty()),
            Agent::ClaudeCode => None,
        }
        .or_else(|| str_at(payload, &["cwd"]))
        .unwrap_or("");
        Some(ShellCall {
            command: command.to_string(),
            cwd: cwd.to_string(),
        })
    }

    pub fn session_id(self, payload: &Value) -> Option<String> {
        let id = str_at(payload, &["session_id"])
            .map(str::to_string)
            .or_else(|| match self {
                Agent::Kiro => std::env::var("KIRO_SESSION_ID").ok(),
                Agent::ClaudeCode => None,
            })?;
        (!id.is_empty()).then_some(id)
    }

    pub fn event(self, payload: &Value) -> Option<&str> {
        str_at(payload, &["hook_event_name"])
    }

    /// The directory the session was launched in, which `cd` does not change. `BATON_SESSION_DIR`
    /// is set by baton's launch paths for every agent; Claude Code also has its own.
    pub fn session_dir(self) -> Option<PathBuf> {
        let env = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
        let dir = env("BATON_SESSION_DIR").or_else(|| match self {
            Agent::ClaudeCode => env("CLAUDE_PROJECT_DIR"),
            Agent::Kiro => None,
        })?;
        let dir = PathBuf::from(dir);
        dir.is_dir().then_some(dir)
    }

    /// How to name baton skill `name` to this agent: kiro has no `plugin:skill` namespace, so
    /// its install renames every skill to `baton-<name>` (scripts/agent/<type>.sh `skill-ref`).
    pub fn skill_ref(self, name: &str) -> String {
        match self {
            Agent::ClaudeCode => format!("baton:{name}"),
            Agent::Kiro => format!("baton-{name}"),
        }
    }

    /// Text for the model at session start: Claude Code takes JSON, kiro plain stdout.
    pub fn context(self, msg: &str) -> Outcome {
        match self {
            Agent::ClaudeCode => Outcome::Say(
                serde_json::json!({"hookSpecificOutput": {
                    "hookEventName": "SessionStart", "additionalContext": msg}})
                .to_string(),
            ),
            Agent::Kiro => Outcome::Say(msg.to_string()),
        }
    }

    /// Text for the model with a prompt the person just sent: Claude Code takes JSON, kiro adds a
    /// `UserPromptSubmit` hook's stdout to the context.
    pub fn prompt_context(self, msg: &str) -> Outcome {
        match self {
            Agent::ClaudeCode => Outcome::Say(
                serde_json::json!({"hookSpecificOutput": {
                    "hookEventName": "UserPromptSubmit", "additionalContext": msg}})
                .to_string(),
            ),
            Agent::Kiro => Outcome::Say(msg.to_string()),
        }
    }

    /// A message for the user that must not block anything.
    pub fn notice(self, sub: &str, msg: &str) -> Outcome {
        match (self, sub) {
            (Agent::ClaudeCode, _) => {
                Outcome::Say(serde_json::json!({ "systemMessage": msg }).to_string())
            }
            (Agent::Kiro, "session-start") => Outcome::Say(msg.to_string()),
            (Agent::Kiro, _) => {
                eprintln!("{msg}");
                Outcome::Allow
            }
        }
    }
}

/// A hook event in neutral terms: what `baton-hook <agent> event` acts on. Only the decoders
/// below know how an agent spells these.
#[derive(Debug, Clone, PartialEq)]
pub enum Ev {
    /// `source`: `startup`, `resume`, `clear` or `compact` (empty when the agent doesn't say).
    SessionStart {
        source: String,
    },
    Prompt {
        text: String,
    },
    PreTool {
        tool: String,
        call: String,
        input: Value,
    },
    Permission {
        tool: String,
        input: Value,
    },
    Notification {
        kind: String,
        message: String,
    },
    /// A tool returned; `failed` when it failed or was dismissed.
    PostTool {
        tool: String,
        call: String,
        failed: bool,
        response: Value,
    },
    Stop {
        message: String,
    },
    WorkerStart {
        id: String,
        agent_type: String,
    },
    WorkerStop {
        id: String,
        agent_type: String,
        report: String,
    },
    SessionEnd {
        reason: String,
    },
}

/// What a decoder read from one hook payload.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub ev: Ev,
    pub session_id: String,
    pub cwd: Option<String>,
    /// `{format, path}` of the agent's own transcript, when the payload names one.
    pub transcript: Option<Value>,
    /// Set when a sub-agent, not the session itself, made the call.
    pub subagent: Option<String>,
}

impl Agent {
    /// Decode a hook payload into a neutral event. `None` for an event baton doesn't record, or a
    /// payload it can't read.
    pub fn decode(self, payload: &Value) -> Option<Decoded> {
        match self {
            Agent::ClaudeCode => decode_claude(payload),
            Agent::Kiro => decode_kiro(payload),
        }
    }

    /// Whether a prompt is what opens a session. kiro fires `UserPromptSubmit` before
    /// `SessionStart` on a new session, and no `SessionStart` at all on `--resume-id`
    /// (docs/kiro-agent-plan.md, Appendix A), so its first prompt, or a prompt to a session that
    /// ended, is the start; its `SessionStart` then changes nothing a prompt already set.
    pub fn prompt_opens_session(self) -> bool {
        matches!(self, Agent::Kiro)
    }

    /// Tools that put a dialog in front of the person.
    pub fn dialog_tool(self, tool: &str) -> bool {
        match self {
            Agent::ClaudeCode => matches!(tool, "AskUserQuestion" | "ExitPlanMode"),
            Agent::Kiro => false,
        }
    }

    /// The reply that ended the turn, for an agent whose `Stop` payload doesn't carry it: kiro's,
    /// from its own session log. `None` when the payload has it, or the log can't be read.
    pub fn logged_reply(self, session_id: &str) -> Option<String> {
        match self {
            Agent::ClaudeCode => None,
            Agent::Kiro => {
                let home = std::env::var_os("KIRO_HOME")
                    .filter(|h| !h.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".kiro")))?;
                kiro_reply(&home.join("sessions"), session_id)
            }
        }
    }

    /// The tools that start a background or sub-agent.
    pub fn worker_tool(self, tool: &str) -> bool {
        match self {
            Agent::ClaudeCode => matches!(tool, "Agent" | "Task"),
            Agent::Kiro => false,
        }
    }
}

fn decode_claude(p: &Value) -> Option<Decoded> {
    let s = |k: &str| str_at(p, &[k]).unwrap_or("").to_string();
    let session_id = s("session_id");
    if session_id.is_empty() {
        return None;
    }
    let ev = match str_at(p, &["hook_event_name"])? {
        "SessionStart" => Ev::SessionStart {
            source: s("source"),
        },
        "UserPromptSubmit" => Ev::Prompt { text: s("prompt") },
        "PreToolUse" => Ev::PreTool {
            tool: s("tool_name"),
            call: s("tool_use_id"),
            input: p.get("tool_input").cloned().unwrap_or(Value::Null),
        },
        "PermissionRequest" => Ev::Permission {
            tool: s("tool_name"),
            input: p.get("tool_input").cloned().unwrap_or(Value::Null),
        },
        // Claude sends a top-level `notification_type`; older versions a nested object.
        "Notification" => {
            let pick = |k: &str, nested: &str| match s(k) {
                v if v.is_empty() => str_at(p, &["notification", nested]).unwrap_or("").into(),
                v => v,
            };
            Ev::Notification {
                kind: pick("notification_type", "type"),
                message: pick("message", "message"),
            }
        }
        e @ ("PostToolUse" | "PostToolUseFailure") => Ev::PostTool {
            tool: s("tool_name"),
            call: s("tool_use_id"),
            failed: e == "PostToolUseFailure",
            response: p.get("tool_response").cloned().unwrap_or(Value::Null),
        },
        "Stop" => Ev::Stop {
            message: s("last_assistant_message"),
        },
        "SubagentStart" => Ev::WorkerStart {
            id: s("agent_id"),
            agent_type: s("agent_type"),
        },
        "SubagentStop" => Ev::WorkerStop {
            id: s("agent_id"),
            agent_type: s("agent_type"),
            report: s("last_assistant_message"),
        },
        "SessionEnd" => Ev::SessionEnd {
            reason: s("reason"),
        },
        _ => return None,
    };
    let transcript = str_at(p, &["transcript_path"])
        .filter(|t| !t.is_empty())
        .map(|t| serde_json::json!({"format": "claude-code-jsonl", "path": t}));
    // A sub-agent's own tool calls carry its id; SubagentStart/Stop name it as the subject instead.
    let subagent = match ev {
        Ev::WorkerStart { .. } | Ev::WorkerStop { .. } => None,
        _ => str_at(p, &["agent_id"])
            .filter(|a| !a.is_empty())
            .map(str::to_string),
    };
    Some(Decoded {
        ev,
        session_id,
        cwd: str_at(p, &["cwd"])
            .filter(|c| !c.is_empty())
            .map(str::to_string),
        transcript,
        subagent,
    })
}

/// kiro's hook payloads (docs/kiro-agent-plan.md, Appendix A): every one carries `session_id`
/// (`sess_…`, also in `$KIRO_SESSION_ID`), `hook_event_name` and `cwd`. There is no tool call id,
/// no last message on `Stop` ([`Agent::logged_reply`] has it), and no sub-agent events. `SessionEnd` has a `reason` (`shutdown`).
///
/// `PermissionRequest` is not recorded: kiro fires it under `--trust-all-tools` too, where nothing
/// waits on the person, and the payload does not say which case it is.
fn decode_kiro(p: &Value) -> Option<Decoded> {
    let s = |k: &str| str_at(p, &[k]).unwrap_or("").to_string();
    let session_id = Agent::Kiro.session_id(p)?;
    let ev = match str_at(p, &["hook_event_name"])? {
        // Fired only by a new launch, never by --resume-id.
        "SessionStart" => Ev::SessionStart {
            source: "startup".into(),
        },
        "UserPromptSubmit" => Ev::Prompt { text: s("prompt") },
        "PreToolUse" => Ev::PreTool {
            tool: s("tool_name"),
            call: String::new(),
            input: p.get("tool_input").cloned().unwrap_or(Value::Null),
        },
        "PostToolUse" => Ev::PostTool {
            tool: s("tool_name"),
            call: String::new(),
            failed: false,
            response: p.get("tool_response").cloned().unwrap_or(Value::Null),
        },
        "Stop" => Ev::Stop {
            message: String::new(),
        },
        "SessionEnd" => Ev::SessionEnd {
            reason: s("reason"),
        },
        _ => return None,
    };
    Some(Decoded {
        ev,
        session_id,
        cwd: str_at(p, &["cwd"])
            .filter(|c| !c.is_empty())
            .map(str::to_string),
        transcript: None,
        subagent: None,
    })
}

/// How much of the end of a kiro session log is read for the last reply.
const KIRO_TAIL: u64 = 1024 * 1024;

/// The last thing kiro said in the last turn of `<sessions>/<hash>/<session_id>/messages.jsonl`.
/// Each line is `{id, timestamp, payload: {type, …}}`; a turn opens with `turn_start`, and a reply
/// is an `assistant` entry whose `operationType` is `Say`. kiro has written it by the time its
/// `Stop` hook runs (checked on kiro-cli 3.8.1).
fn kiro_reply(sessions: &std::path::Path, session_id: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    if session_id.is_empty() || session_id.contains(['/', '\\']) || session_id.starts_with('.') {
        return None;
    }
    let log = std::fs::read_dir(sessions)
        .ok()?
        .flatten()
        .map(|d| d.path().join(session_id).join("messages.jsonl"))
        .find(|p| p.is_file())?;
    let mut f = std::fs::File::open(log).ok()?;
    let from = f.metadata().ok()?.len().saturating_sub(KIRO_TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail).ok()?;
    let mut said = None;
    // A cut or half-written line doesn't parse and is passed over.
    for line in tail.split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match str_at(&v, &["payload", "type"]) {
            Some("turn_start") => said = None,
            Some("assistant") if str_at(&v, &["payload", "operationType"]) == Some("Say") => {
                said = str_at(&v, &["payload", "content"])
                    .filter(|c| !c.trim().is_empty())
                    .map(str::to_string)
                    .or(said);
            }
            _ => {}
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_claude_code_events() {
        let d = Agent::ClaudeCode
            .decode(
                &json!({"session_id":"s","hook_event_name":"UserPromptSubmit","prompt":"hi",
                            "cwd":"/w","transcript_path":"/t.jsonl"}),
            )
            .unwrap();
        assert_eq!(d.ev, Ev::Prompt { text: "hi".into() });
        assert_eq!(d.transcript.unwrap()["format"], "claude-code-jsonl");
        assert_eq!(d.cwd.as_deref(), Some("/w"));
        let d = Agent::ClaudeCode
            .decode(&json!({"session_id":"s","hook_event_name":"Notification",
                            "notification":{"type":"idle_prompt","message":"m"}}))
            .unwrap();
        assert_eq!(
            d.ev,
            Ev::Notification {
                kind: "idle_prompt".into(),
                message: "m".into()
            }
        );
        let d = Agent::ClaudeCode
            .decode(
                &json!({"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Read",
                            "agent_id":"a1","tool_use_id":"t1"}),
            )
            .unwrap();
        assert_eq!(d.subagent.as_deref(), Some("a1"));
        let d = Agent::ClaudeCode
            .decode(
                &json!({"session_id":"s","hook_event_name":"SubagentStop","agent_id":"a1",
                            "agent_type":"Explore","last_assistant_message":"done"}),
            )
            .unwrap();
        assert!(d.subagent.is_none());
        assert!(matches!(d.ev, Ev::WorkerStop { ref report, .. } if report == "done"));
        let d = Agent::ClaudeCode
            .decode(&json!({"session_id":"s","hook_event_name":"PostToolUseFailure","tool_name":"AskUserQuestion"}))
            .unwrap();
        assert!(matches!(d.ev, Ev::PostTool { failed: true, .. }));
        for p in [
            json!({"hook_event_name":"Stop"}),
            json!({"session_id":"s","hook_event_name":"PreCompact"}),
            json!(null),
        ] {
            assert!(Agent::ClaudeCode.decode(&p).is_none(), "{p}");
        }
    }

    #[test]
    fn reads_the_last_reply_of_a_kiro_session() {
        let dir = std::env::temp_dir().join(format!("baton-hook-kiro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("other/sess_0")).unwrap();
        let s = dir.join("a6a3/sess_1");
        std::fs::create_dir_all(&s).unwrap();
        let write = |entries: &[Value], end: &str| {
            let l: Vec<String> = entries
                .iter()
                .map(|p| json!({"id":"x","timestamp":1,"payload":p}).to_string())
                .collect();
            std::fs::write(s.join("messages.jsonl"), l.join("\n") + end).unwrap();
        };
        let say = |t: &str| json!({"type":"assistant","content":t,"operationType":"Say"});
        let turn = json!({"type":"turn_start","turnId":"t"});
        let think = json!({"type":"assistant","content":"...","operationType":"Reasoning"});
        write(
            &[
                turn.clone(),
                say("old"),
                turn.clone(),
                say("first"),
                say("Merge?\n1. Yes"),
                think,
            ],
            "\n{\"half",
        );
        assert_eq!(
            kiro_reply(&dir, "sess_1").as_deref(),
            Some("Merge?\n1. Yes")
        );
        // A turn that said nothing has no reply; the turn before it is not its own.
        write(&[turn.clone(), say("old"), turn.clone()], "\n");
        assert_eq!(kiro_reply(&dir, "sess_1"), None);
        // Only the end of a long log is read.
        write(
            &[turn, say(&"x".repeat(KIRO_TAIL as usize)), say("end")],
            "\n",
        );
        assert_eq!(kiro_reply(&dir, "sess_1").as_deref(), Some("end"));
        for id in ["sess_2", "", "../a6a3/sess_1"] {
            assert_eq!(kiro_reply(&dir, id), None, "{id}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skill_ref_matches_each_install() {
        assert_eq!(Agent::ClaudeCode.skill_ref("resume"), "baton:resume");
        assert_eq!(Agent::Kiro.skill_ref("resume"), "baton-resume");
    }
    use serde_json::json;

    #[test]
    fn claude_code_reads_bash() {
        let p = json!({"tool_name":"Bash","cwd":"/w","tool_input":{"command":"git commit"}});
        let c = Agent::ClaudeCode.shell_call(&p).unwrap();
        assert_eq!((c.command.as_str(), c.cwd.as_str()), ("git commit", "/w"));
        assert!(Agent::Kiro.shell_call(&p).is_none());
    }

    #[test]
    fn kiro_reads_execute_bash_and_its_cwd() {
        let p = json!({"tool_name":"execute_bash","cwd":"/s",
                       "tool_input":{"command":"git push","cwd":"/t"}});
        let c = Agent::Kiro.shell_call(&p).unwrap();
        assert_eq!((c.command.as_str(), c.cwd.as_str()), ("git push", "/t"));
        let p = json!({"tool_name":"execute_bash","cwd":"/s","tool_input":{"command":"ls"}});
        assert_eq!(Agent::Kiro.shell_call(&p).unwrap().cwd, "/s");
        assert!(Agent::ClaudeCode.shell_call(&p).is_none());
    }

    #[test]
    fn decodes_kiro_events() {
        let k = |e: &str, extra: Value| {
            let mut v = json!({"session_id":"sess_1","hook_event_name":e,"cwd":"/w"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Agent::Kiro.decode(&v)
        };
        let d = k("UserPromptSubmit", json!({"prompt":"run baton-resume"})).unwrap();
        assert_eq!(
            d.ev,
            Ev::Prompt {
                text: "run baton-resume".into()
            }
        );
        assert_eq!(
            (d.session_id.as_str(), d.cwd.as_deref()),
            ("sess_1", Some("/w"))
        );
        assert!(d.transcript.is_none() && d.subagent.is_none());
        assert_eq!(
            k("SessionStart", json!({})).unwrap().ev,
            Ev::SessionStart {
                source: "startup".into()
            }
        );
        let d = k(
            "PreToolUse",
            json!({"tool_name":"execute_bash","tool_input":{"command":"ls"}}),
        );
        assert!(matches!(d.unwrap().ev, Ev::PreTool { tool, .. } if tool == "execute_bash"));
        let d = k(
            "PostToolUse",
            json!({"tool_name":"fs_read","tool_response":"Output:\nx"}),
        );
        assert!(matches!(d.unwrap().ev, Ev::PostTool { failed: false, .. }));
        assert_eq!(
            k("Stop", json!({})).unwrap().ev,
            Ev::Stop {
                message: String::new()
            }
        );
        assert_eq!(
            k("SessionEnd", json!({"reason": "shutdown"})).unwrap().ev,
            Ev::SessionEnd {
                reason: "shutdown".into()
            }
        );
        // Fired under --trust-all-tools too, with nothing waiting on the person.
        assert!(
            k(
                "PermissionRequest",
                json!({"permission":{"capability":"skill"}})
            )
            .is_none()
        );
        assert!(Agent::Kiro.prompt_opens_session() && !Agent::ClaudeCode.prompt_opens_session());
    }

    #[test]
    fn other_tools_and_bad_payloads_are_ignored() {
        for p in [
            json!(null),
            json!("git commit"),
            json!({"tool_name":"Write","tool_input":{"command":"git commit"}}),
            json!({"tool_name":"Bash","x":"git commit"}),
            json!({"tool_name":"Bash","tool_input":{"command":""}}),
        ] {
            assert!(Agent::ClaudeCode.shell_call(&p).is_none(), "{p}");
        }
    }

    #[test]
    fn session_start_output_shapes() {
        let Outcome::Say(s) = Agent::ClaudeCode.context("hi") else {
            panic!()
        };
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["hookSpecificOutput"]["additionalContext"], "hi");
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        let Outcome::Say(s) = Agent::Kiro.context("hi") else {
            panic!()
        };
        assert_eq!(s, "hi");
    }
}
