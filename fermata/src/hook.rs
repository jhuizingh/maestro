//! `fermata hook <event>`: retired. baton's own hooks write every session's state to its state
//! directory, which fermata reads (`state`). The subcommand stays as a no-op that drains its
//! input and exits 0, so a machine still holding the old `fermata` plugin gets no hook errors.

/// Read and discard the hook's input.
pub fn run() {
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
}

/// Text Claude Code submits on an agent's or the system's behalf, never a person's.
const INJECTED: &[&str] = &[
    "<agent-message",
    "<task-notification",
    "[SYSTEM NOTIFICATION",
];

pub fn injected(prompt: &str) -> bool {
    let p = prompt.trim_start();
    INJECTED.iter().any(|m| p.starts_with(m))
}

#[cfg(test)]
mod tests {
    #[test]
    fn injected_text() {
        assert!(super::injected("  <task-notification>x"));
        assert!(!super::injected("[fermata x-1] go"));
    }
}
