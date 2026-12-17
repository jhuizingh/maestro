//! `baton-hook`: baton's agent hooks as one binary (docs/kiro-agent-plan.md §4.2).
//!
//! `baton-hook <agent> session-start | pre-tool | event`, with the hook payload on stdin, and
//! `baton-hook state write | remove | prune` for the lifecycle skills' state writes, and `state
//! derive` for the workflow state derivation, and `state sessions` to read the live sessions.
//! `<agent>` picks the decoder, so each agent's payload shape is read in one place (`agent.rs`). The hot paths are
//! native; the slow paths call the same baton scripts the shell hooks did, so the two agree.
//!
//! Fails open: a missing script, an unreadable payload or a panic allows the call and says nothing.

mod agent;
mod asks;
mod event;
mod glob;
mod guard_foreign;
mod guard_primary;
mod launch;
mod once;
mod proc;
mod refresh;
mod session_start;
mod state_cmd;
mod who;

use agent::Agent;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: baton-hook [--baton-root DIR] [--plugin-version V] <claude-code|kiro> <session-start|pre-tool|event>
       baton-hook state <write|remove|prune|derive|sessions|refresh> … (baton-hook state --help)
       baton-hook [--baton-root DIR] launch --agent A --dir DIR (--pid PID | --record-only)
       baton-hook --version";

/// Everything a hook needs: who called, where baton's scripts are, and the payload.
pub struct Hook {
    pub agent: Agent,
    pub baton: PathBuf,
    pub payload: serde_json::Value,
}

/// What a hook decided.
pub enum Outcome {
    Allow,
    /// Allow, printing this to stdout (already in the agent's format).
    Say(String),
    /// Refuse the tool call; the text goes to the model.
    Block(String),
}

struct Args {
    baton: Option<PathBuf>,
    plugin_version: Option<String>,
    agent: Agent,
    sub: String,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut baton, mut plugin_version, mut pos) = (None, None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--baton-root" => baton = it.next().map(PathBuf::from),
            "--plugin-version" => plugin_version = it.next().cloned(),
            _ if a.starts_with("--") => return Err(format!("unknown option '{a}'")),
            _ => pos.push(a.clone()),
        }
    }
    let [agent, sub] = pos.as_slice() else {
        return Err("expected <agent> <subcommand>".into());
    };
    let agent = Agent::parse(agent).ok_or_else(|| format!("unknown agent '{agent}'"))?;
    if !matches!(sub.as_str(), "session-start" | "pre-tool" | "event") {
        return Err(format!("unknown subcommand '{sub}'"));
    }
    let baton = baton.or_else(|| std::env::var_os("BATON_ROOT").map(PathBuf::from));
    Ok(Args {
        baton,
        plugin_version,
        agent,
        sub: sub.clone(),
    })
}

/// The arguments after `state`, when this is a `state` command (the shim's options may precede it).
fn state_args(argv: &[String]) -> Option<&[String]> {
    let mut i = 0;
    while i < argv.len() && matches!(argv[i].as_str(), "--baton-root" | "--plugin-version") {
        i += 2;
    }
    (argv.get(i).map(String::as_str) == Some("state")).then(|| &argv[i + 1..])
}

/// The arguments after `launch`, and the baton root given before it, when this is `launch`.
fn launch_args(argv: &[String]) -> Option<(Option<PathBuf>, &[String])> {
    let (mut i, mut root) = (0, None);
    while i < argv.len() && matches!(argv[i].as_str(), "--baton-root" | "--plugin-version") {
        if argv[i] == "--baton-root" {
            root = argv.get(i + 1).map(PathBuf::from);
        }
        i += 2;
    }
    (argv.get(i).map(String::as_str) == Some("launch")).then(|| (root, &argv[i + 1..]))
}

/// The major version of `x.y.z`; `None` when it doesn't parse.
fn major(v: &str) -> Option<u64> {
    v.trim()
        .trim_start_matches('v')
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// The version in the plugin's `.claude-plugin/plugin.json`; `None` when it can't be read, which
/// skips the check rather than refusing.
fn plugin_version(baton: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(baton.join(".claude-plugin/plugin.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(v.get("version")?.as_str()?.to_string())
}

fn run(args: Args, payload: serde_json::Value) -> Outcome {
    let Some(baton) = args.baton.and_then(|b| std::fs::canonicalize(b).ok()) else {
        return Outcome::Allow;
    };
    let plugin_version = args.plugin_version.or_else(|| plugin_version(&baton));
    let hook = Hook {
        agent: args.agent,
        baton,
        payload,
    };
    let ours = env!("CARGO_PKG_VERSION");
    if let Some(pv) = &plugin_version
        && major(pv) != major(ours)
    {
        if args.sub == "event" {
            return Outcome::Allow;
        }
        // Refuse a plugin major this binary was not built for, and say so once per session.
        let msg = format!(
            "baton: baton-hook {ours} does not support baton plugin {pv}, so baton's hooks are off \
             (the guards allow everything). Run baton:doctor to reinstall the binary."
        );
        let sid = hook.agent.session_id(&hook.payload);
        return match sid.and_then(|s| once::first("skew", &s).ok()) {
            Some(true) => hook.agent.notice(&args.sub, &msg),
            _ => Outcome::Allow,
        };
    }
    match args.sub.as_str() {
        "session-start" => session_start::run(&hook),
        "event" => event::run(&hook),
        _ => match guard_primary::run(&hook) {
            Outcome::Allow => guard_foreign::run(&hook),
            other => other,
        },
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--version" || a == "-V") {
        println!("baton-hook {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if let Some(rest) = state_args(&argv) {
        if rest.iter().any(|a| a == "--help" || a == "-h") {
            println!("{}", state_cmd::USAGE);
            return ExitCode::SUCCESS;
        }
        return ExitCode::from(state_cmd::main(rest, None));
    }
    if let Some((root, rest)) = launch_args(&argv) {
        let root = root.or_else(|| std::env::var_os("BATON_ROOT").map(PathBuf::from));
        return ExitCode::from(launch::main(rest, root));
    }
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("baton-hook: {e}\n{USAGE}");
            return ExitCode::from(1);
        }
    };
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let payload = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
    match std::panic::catch_unwind(move || run(args, payload)) {
        Ok(Outcome::Say(s)) => {
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{s}");
            ExitCode::SUCCESS
        }
        Ok(Outcome::Block(s)) => {
            eprint!("{s}");
            ExitCode::from(2)
        }
        Ok(Outcome::Allow) | Err(_) => ExitCode::SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Args, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_the_two_forms() {
        let a = args(&[
            "--baton-root",
            "/b",
            "--plugin-version",
            "1.2.3",
            "kiro",
            "pre-tool",
        ])
        .unwrap();
        assert_eq!(a.agent, Agent::Kiro);
        assert_eq!(a.sub, "pre-tool");
        assert_eq!(a.plugin_version.as_deref(), Some("1.2.3"));
        assert!(args(&["claude-code", "session-start"]).is_ok());
    }

    #[test]
    fn rejects_unknown_input() {
        assert!(args(&["codex", "pre-tool"]).is_err());
        assert!(args(&["kiro", "evnt"]).is_err());
        assert!(args(&["kiro"]).is_err());
        assert!(args(&["--nope", "kiro", "pre-tool"]).is_err());
    }

    #[test]
    fn finds_state_commands() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            state_args(&v(&["--baton-root", "/b", "state", "prune"])).unwrap(),
            &v(&["prune"])[..]
        );
        assert!(state_args(&v(&["claude-code", "event"])).is_none());
        let argv = v(&["--baton-root", "/b", "launch", "--dir", "/w"]);
        let (root, rest) = launch_args(&argv).unwrap();
        assert_eq!(
            (root, rest),
            (Some(PathBuf::from("/b")), &v(&["--dir", "/w"])[..])
        );
        assert!(launch_args(&v(&["state", "launch"])).is_none());
        assert!(args(&["claude-code", "event"]).is_ok());
    }

    #[test]
    fn reads_majors() {
        assert_eq!(major("0.32.0"), Some(0));
        assert_eq!(major("v1.0.0"), Some(1));
        assert_eq!(major("x"), None);
    }
}
