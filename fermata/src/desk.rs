//! What a client does on the viewer's own machine: their tmux client and their browser.
//! Not part of the API: a server cannot move another machine's terminal.
use crate::actions::tmux;
use crate::api::Pane;
use anyhow::{Result, bail};

pub trait Terminal: Send + Sync {
    /// Switch the client to a pane id (`%NN`) or a session (`=name`).
    fn switch_client(&self, target: &str) -> Result<()>;
    fn new_window(&self, dir: &str) -> Result<()>;
    fn open_url(&self, url: &str) -> Result<()>;
}

/// `dry_run` looks but moves nothing.
struct Real {
    dry_run: bool,
}

impl Terminal for Real {
    fn switch_client(&self, target: &str) -> Result<()> {
        if self.dry_run {
            return Ok(());
        }
        tmux(&["switch-client", "-t", target]).map(|_| ())
    }
    fn new_window(&self, dir: &str) -> Result<()> {
        if self.dry_run {
            return Ok(());
        }
        tmux(&["new-window", "-c", dir]).map(|_| ())
    }
    fn open_url(&self, url: &str) -> Result<()> {
        Ok(open::that_detached(url)?)
    }
}

/// Where `w` goes: the pane answers to the task are delivered to.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub pane: Pane,
    /// The task's own session, not the orchestrator.
    pub own: bool,
    /// The pane of the task's agent that hasn't started, and why it hasn't (its state).
    pub launch: Option<String>,
}

pub struct Desk {
    pub term: Box<dyn Terminal>,
    /// Running inside tmux, so `switch-client` has a client to move.
    pub in_tmux: bool,
    pub dry_run: bool,
}

impl Desk {
    pub fn new(dry_run: bool) -> Self {
        Self {
            term: Box::new(Real { dry_run }),
            in_tmux: std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()),
            dry_run,
        }
    }

    pub fn jump(&self, p: &Pane) -> Result<String> {
        self.switch(&p.id, &p.label)
    }

    fn switch(&self, target: &str, label: &str) -> Result<String> {
        if !self.in_tmux {
            bail!("not inside tmux; run: tmux attach -t '{target}'");
        }
        self.term.switch_client(target)?;
        Ok(if self.dry_run {
            format!("dry-run: would jump to {label}")
        } else {
            format!("jumped to {label}")
        })
    }

    /// `w` on a task: the pane an answer to it would be delivered to — its own live Claude
    /// pane, else the orchestrator's. Never a fresh window: `W` is that. `target` is the pane
    /// and whether it is the task's own, or why there is none.
    pub fn open_task(&self, target: Result<Target, String>) -> String {
        match target {
            Ok(Target {
                pane,
                launch: Some(why),
                ..
            }) => self
                .switch(&pane.id, &format!("its pane, {}", pane.label))
                .map(|m| format!("session not started ({why}); {m}"))
                .unwrap_or_else(|e| format!("jump: {e}")),
            Ok(Target {
                pane, own: true, ..
            }) => self.jump(&pane).unwrap_or_else(|e| format!("jump: {e}")),
            Ok(Target {
                pane, own: false, ..
            }) => self
                .switch(&pane.id, &format!("the orchestrator, {}", pane.label))
                .map(|m| format!("no live session; {m}, where answers go"))
                .unwrap_or_else(|e| format!("jump: {e}")),
            Err(why) => format!("{why}; W opens a new window"),
        }
    }

    pub fn new_window(&self, dir: &str) -> String {
        match self.term.new_window(dir) {
            Ok(()) => format!("opened tmux window in {dir}"),
            Err(e) => format!("tmux: {e}"),
        }
    }

    pub fn open_url(&self, url: &str) -> String {
        match self.term.open_url(url) {
            Ok(()) => format!("opened {url}"),
            Err(e) => format!("open failed: {e}"),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    pub type Calls = Arc<Mutex<Vec<String>>>;

    /// Records what would have moved, in order.
    struct Fake {
        calls: Calls,
    }

    impl Fake {
        fn call(&self, s: String) -> Result<()> {
            self.calls.lock().unwrap().push(s);
            Ok(())
        }
    }

    impl Terminal for Fake {
        fn switch_client(&self, t: &str) -> Result<()> {
            self.call(format!("switch-client {t}"))
        }
        fn new_window(&self, d: &str) -> Result<()> {
            self.call(format!("new-window {d}"))
        }
        fn open_url(&self, u: &str) -> Result<()> {
            self.call(format!("open {u}"))
        }
    }

    pub fn fake(in_tmux: bool) -> (Desk, Calls) {
        let calls = Calls::default();
        let d = Desk {
            term: Box::new(Fake {
                calls: calls.clone(),
            }),
            in_tmux,
            dry_run: false,
        };
        (d, calls)
    }

    fn target(id: &str, label: &str, own: bool) -> Result<Target, String> {
        Ok(Target {
            pane: Pane {
                id: id.into(),
                label: label.into(),
            },
            own,
            launch: None,
        })
    }

    #[test]
    fn w_jumps_to_the_live_session_pane() {
        let (d, calls) = fake(true);
        let m = d.open_task(target("%1", "a:1.1", true));
        assert_eq!(m, "jumped to a:1.1");
        assert_eq!(*calls.lock().unwrap(), vec!["switch-client %1"]);
    }

    /// The bug this guards: `w` on a task with no session opened an empty window, while an
    /// answer to it went to the orchestrator.
    #[test]
    fn w_without_a_session_goes_where_answers_go() {
        let (d, calls) = fake(true);
        let m = d.open_task(target("%9", "jbh-home:1.1", false));
        assert_eq!(
            m,
            "no live session; jumped to the orchestrator, jbh-home:1.1, where answers go"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["switch-client %9"]);
    }

    /// A task whose agent hasn't started: `w` opens its pane (the trust prompt is there), never
    /// the orchestrator's.
    #[test]
    fn w_opens_the_pane_of_an_agent_that_has_not_started() {
        let (d, calls) = fake(true);
        let m = d.open_task(Ok(Target {
            pane: Pane {
                id: "%3".into(),
                label: "a:1.2".into(),
            },
            own: true,
            launch: Some("agent didn't start (trust prompt? crash?)".into()),
        }));
        assert_eq!(
            m,
            "session not started (agent didn't start (trust prompt? crash?)); jumped to its pane, a:1.2"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["switch-client %3"]);
    }

    #[test]
    fn w_with_nowhere_to_go_opens_nothing() {
        let (d, calls) = fake(true);
        let m = d.open_task(Err("no live session and no orchestrator".into()));
        assert_eq!(
            m,
            "no live session and no orchestrator; W opens a new window"
        );
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn w_outside_tmux_gives_an_attach_hint() {
        let (d, calls) = fake(false);
        let m = d.open_task(target("%1", "a:1.1", true));
        assert!(m.contains("tmux attach -t '%1'"), "{m}");
        let m = d.open_task(target("%9", "o:1.1", false));
        assert!(m.contains("tmux attach -t '%9'"), "{m}");
        assert!(calls.lock().unwrap().is_empty());
    }

    /// `w` against real tmux: needs a client to move, so run it inside a throwaway server
    /// (`tmux -L x`), with `FERMATA_W_TEST=1` and `--ignored`. It skips otherwise.
    #[test]
    #[ignore]
    fn open_task_moves_the_real_client() {
        if std::env::var("FERMATA_W_TEST").as_deref() != Ok("1")
            || std::env::var_os("TMUX").is_none()
        {
            eprintln!("skipped: set FERMATA_W_TEST=1 and run inside a throwaway tmux server");
            return;
        }
        let tag = std::process::id();
        let (live, home) = (format!("fw-live-{tag}"), format!("fw-home-{tag}"));
        let dir = std::env::temp_dir()
            .to_string_lossy()
            .trim_end_matches('/')
            .to_string();
        for n in [&live, &home] {
            tmux(&["new-session", "-d", "-s", n, "-c", &dir, "sleep 60"]).unwrap();
        }
        let pane = |n: &str| {
            let id = tmux(&["display", "-p", "-t", &format!("={n}:"), "#{pane_id}"]).unwrap();
            Pane {
                id: id.trim().into(),
                label: n.into(),
            }
        };
        let client = || tmux(&["list-clients", "-F", "#{client_session}"]).unwrap();
        let d = Desk::new(false);
        let m1 = d.open_task(Ok(Target {
            pane: pane(&live),
            own: true,
            launch: None,
        }));
        let c1 = client();
        let m2 = d.open_task(Ok(Target {
            pane: pane(&home),
            own: false,
            launch: None,
        }));
        let c2 = client();
        for n in [&live, &home] {
            let _ = tmux(&["kill-session", "-t", &format!("={n}")]);
        }
        assert!(m1.starts_with("jumped to"), "{m1}");
        assert!(c1.contains(&live), "{c1}");
        assert!(m2.contains("where answers go"), "{m2}");
        assert!(c2.contains(&home), "{c2}");
    }
}
