//! File watching (kqueue/FSEvents via `notify`): baton's state directory, every context in it.
use crate::log;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// A task file or a `context.json`: what baton knows of the tracker and the forge.
    Tasks,
    /// A session file or an event log.
    Sessions,
}

/// What an event in the state directory means. Only `.json` and `.jsonl` files (and the
/// directories) count, never a dot name (temporary files and locks). An event naming a task
/// file or a `context.json` is a task change; one that cannot say what it names is both.
fn classify(ev: Event, root: &Path) -> Vec<Change> {
    if matches!(ev.kind, EventKind::Access(_)) {
        return vec![];
    }
    if ev.need_rescan() || ev.paths.is_empty() {
        return vec![Change::Tasks, Change::Sessions];
    }
    let dot = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
    };
    let (mut tasks, mut sessions) = (false, false);
    for p in &ev.paths {
        let rel = p.strip_prefix(root).unwrap_or(p);
        let json = p.extension().is_some_and(|x| x == "json" || x == "jsonl");
        if p == root || (!json && !dot(p) && rel.components().count() <= 2) {
            // The root, a context's directory or one of its subdirectories.
            tasks = true;
            sessions = true;
            continue;
        }
        if !json || dot(p) {
            continue;
        }
        let task = rel
            .components()
            .nth(1)
            .is_some_and(|c| c.as_os_str() == "tasks")
            || p.file_name().is_some_and(|n| n == "context.json");
        if task {
            tasks = true;
        } else {
            sessions = true;
        }
    }
    let mut v = vec![];
    if tasks {
        v.push(Change::Tasks);
    }
    if sessions {
        v.push(Change::Sessions);
    }
    v
}

/// Keep it for as long as events are wanted.
#[derive(Default)]
pub struct Watching {
    _watchers: Vec<notify::RecommendedWatcher>,
}

/// Watch the state directory, every context in it, as one tree.
pub fn start_state(root: &Path, tx: Sender<Change>) -> Watching {
    let mut out = Watching::default();
    if !root.exists() {
        return out;
    }
    // Events name canonical paths; watching one makes that so on every platform.
    let at: PathBuf = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let base = at.clone();
    let w = notify::recommended_watcher(move |r: notify::Result<Event>| {
        if let Ok(ev) = r {
            for c in classify(ev, &base) {
                let _ = tx.send(c);
            }
        }
    });
    match w {
        Ok(mut w) => match w.watch(&at, RecursiveMode::Recursive) {
            Ok(()) => out._watchers.push(w),
            Err(e) => log::warn(format!("watch {}: {e}", root.display())),
        },
        Err(e) => log::warn(format!("watcher: {e}")),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, Flag, ModifyKind};

    fn ev(paths: &[&str]) -> Event {
        let mut e = Event::new(EventKind::Modify(ModifyKind::Any));
        e.paths = paths.iter().map(PathBuf::from).collect();
        e
    }

    #[test]
    fn state_events() {
        let root = Path::new("/s");
        let got = |e| classify(e, root);
        let (t, s) = (Change::Tasks, Change::Sessions);
        assert_eq!(got(ev(&["/s/work/sessions/a.json"])), [s]);
        assert_eq!(got(ev(&["/s/work/events/l.jsonl"])), [s]);
        assert_eq!(got(ev(&["/s/work/tasks/wk-1.json"])), [t]);
        assert_eq!(got(ev(&["/s/work/context.json"])), [t]);
        assert_eq!(
            got(ev(&[
                "/s/work/tasks/.wk-1.json.tmp.1.2",
                "/s/work/sessions/a.json"
            ])),
            [s]
        );
        assert!(got(ev(&["/s/work/tasks/.wk-1.json.lock"])).is_empty());
        assert!(got(ev(&["/s/work/.refresh.log"])).is_empty());
        assert_eq!(got(ev(&["/s"])), [t, s]);
        assert_eq!(got(ev(&["/s/work/tasks"])), [t, s]);
        assert_eq!(got(ev(&[])), [t, s]);
        let dropped = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(got(dropped), [t, s]);
        let mut read = ev(&["/s/work/tasks/wk-1.json"]);
        read.kind = EventKind::Access(AccessKind::Any);
        assert!(got(read).is_empty());
    }
}
