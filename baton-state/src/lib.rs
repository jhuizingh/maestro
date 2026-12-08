//! baton's state directory: the types, the writer and the reader shared by `baton-hook` (which
//! writes it) and fermata (which reads it).
//!
//! The contract is `baton/references/state.md`; this crate is its Rust form. Where the two
//! differ, the file wins, and a change to either is made to both in one change.
//!
//! - [`model`]: the task, session and event shapes, keeping fields this version doesn't know.
//! - [`observed`]: the parts copied from the tracker and the forge, each with `observed_at`, and
//!   the context summary (`context.json`).
//! - [`Store`]: the writer for one context. Snapshots are rewritten under a lock, atomically, and
//!   only when something a reader shows changed; events are appended one line per write.
//! - [`launch`]: provisional session records, written at launch and taken over by the agent's
//!   session-start hook.
//! - [`read`]: the reader: snapshots, and event logs read incrementally from an offset.
//! - [`workflow`]: the workflow state model's derivation (`baton/references/workflow-state.md`):
//!   phase, ball and flags from the facts a caller gathered.

pub mod launch;
pub mod model;
pub mod observed;
pub mod paths;
pub mod read;
mod store;
pub mod text;
pub mod workflow;

pub use launch::{Launch, LaunchState};
pub use model::{Activity, Event, Session, Task, Tmux, Waiting, Workflow};
pub use observed::{
    Ancestor, BranchEntry, Checks, Counts, Decision, Observed, ObservedChange, Remote, Review, Run,
    Summary, TaskList, TrackerTask, Whoami,
};
pub use store::{Store, Written};

/// The schema version this crate reads and writes. Fields are only ever added within it; files
/// of any other version are not read (state.md, "Schema version").
pub const SCHEMA: u32 = 2;

/// A time as the contract writes it: RFC 3339, UTC, second precision, with a `Z`.
pub fn stamp(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Parse a contract time; `None` for anything else.
pub fn parse_time(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc))
}

/// Whether a process with this pid exists on this machine. A session whose `pid` is set, isn't
/// alive and isn't `ended` is dead (state.md, "Session status").
pub fn pid_alive(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill(2) with signal 0 only checks existence; EPERM still means it exists.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_round_trip() {
        let t = parse_time("2026-12-03T18:08:05Z").unwrap();
        assert_eq!(stamp(t), "2026-12-03T18:08:05Z");
        assert!(parse_time("yesterday").is_none());
    }

    #[test]
    fn our_own_pid_is_alive() {
        assert!(pid_alive(std::process::id() as i64));
        assert!(!pid_alive(0));
        assert!(!pid_alive(-4));
    }
}
