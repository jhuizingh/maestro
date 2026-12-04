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

#[cfg(test)]
mod tests {
    use super::*;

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
