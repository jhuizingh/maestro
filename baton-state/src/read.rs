//! The reader (state.md, "Reading it"). Readers never lock and never write.

use crate::model::{Event, Session, Task};
use crate::observed::Summary;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Why a snapshot or a line couldn't be used.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// No such file (a vanished task file means "finished").
    Missing,
    /// Written by a newer schema than [`crate::SCHEMA`]: skip it, say so once.
    NewerSchema(u64),
    /// Written by an older schema: history from before an upgrade, skipped without a report.
    OlderSchema(u64),
    /// Doesn't parse as this kind of file.
    Bad(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Missing => write!(f, "no such file"),
            ReadError::NewerSchema(n) => write!(f, "schema {n} is newer than {}", crate::SCHEMA),
            ReadError::OlderSchema(n) => write!(f, "schema {n} is older than {}", crate::SCHEMA),
            ReadError::Bad(e) => write!(f, "does not parse: {e}"),
        }
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ReadError> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| ReadError::Bad(e.to_string()))?;
    match v.get("schema").and_then(Value::as_u64) {
        Some(n) if n > crate::SCHEMA as u64 => return Err(ReadError::NewerSchema(n)),
        Some(n) if n < crate::SCHEMA as u64 => return Err(ReadError::OlderSchema(n)),
        Some(_) => {}
        None => return Err(ReadError::Bad("no schema".into())),
    }
    serde_json::from_value(v).map_err(|e| ReadError::Bad(e.to_string()))
}

/// One snapshot file.
pub fn snapshot<T: DeserializeOwned>(path: &Path) -> Result<T, ReadError> {
    match fs::read(path) {
        Ok(b) => parse(&b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(ReadError::Missing),
        Err(e) => Err(ReadError::Bad(e.to_string())),
    }
}

/// The state files in `dir` (`*.json`, skipping dot names), sorted by name, each parsed.
pub fn snapshots<T: DeserializeOwned>(dir: &Path) -> Vec<(PathBuf, Result<T, ReadError>)> {
    let mut paths: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.') && n.ends_with(".json"))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let r = snapshot(&p);
            (p, r)
        })
        .collect()
}

/// The contexts with a directory under `contexts_root`, sorted.
pub fn contexts(contexts_root: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(contexts_root)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| crate::paths::valid_context(n))
        .collect();
    out.sort();
    out
}

/// One context's directory, read.
pub struct Context {
    pub dir: PathBuf,
}

impl Context {
    pub fn new(contexts_root: &Path, name: &str) -> Self {
        Context {
            dir: contexts_root.join(name),
        }
    }

    /// `context.json`: who you are, the counts and the active tasks.
    pub fn summary(&self) -> Result<Summary, ReadError> {
        snapshot(&self.dir.join(crate::paths::SUMMARY))
    }

    pub fn tasks(&self) -> Vec<(PathBuf, Result<Task, ReadError>)> {
        snapshots(&self.dir.join("tasks"))
    }

    pub fn sessions(&self) -> Vec<(PathBuf, Result<Session, ReadError>)> {
        snapshots(&self.dir.join("sessions"))
    }

    /// `launches/`: provisional session records, for agents launched whose hook hasn't run.
    pub fn launches(&self) -> Vec<(PathBuf, Result<crate::Launch, ReadError>)> {
        snapshots(&self.dir.join(crate::launch::DIR))
    }

    /// The event logs present: `events/*.jsonl`, skipping dot names.
    pub fn logs(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = fs::read_dir(self.dir.join("events"))
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.') && n.ends_with(".jsonl"))
            })
            .collect();
        out.sort();
        out
    }
}

/// The sessions still running on this machine, across every context under `contexts_root` (or
/// only `context`): neither `ended` nor dead by `alive` (state.md, "Session status"). Sorted by
/// context, then file name. Files that can't be used are skipped and returned as
/// `(path, why)`, for the caller to report.
pub fn live_sessions(
    contexts_root: &Path,
    context: Option<&str>,
    alive: impl Fn(i64) -> bool,
) -> (Vec<Session>, Vec<(PathBuf, ReadError)>) {
    let names = match context {
        Some(c) => vec![c.to_string()],
        None => contexts(contexts_root),
    };
    let (mut live, mut bad) = (Vec::new(), Vec::new());
    for name in names {
        for (p, r) in Context::new(contexts_root, &name).sessions() {
            match r {
                Ok(s) if s.status != "ended" && !s.dead(&alive) => live.push(s),
                Ok(_) | Err(ReadError::OlderSchema(_)) => {}
                Err(e) => bad.push((p, e)),
            }
        }
    }
    (live, bad)
}

/// Reads an event log incrementally: each call returns only the lines finished since the last.
pub struct Cursor {
    pub path: PathBuf,
    /// Bytes read so far: the start of the first unfinished line.
    pub offset: u64,
}

impl Cursor {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Cursor {
            path: path.into(),
            offset: 0,
        }
    }

    /// The finished lines since the last call, each parsed; lines of an older schema are skipped.
    /// A final line without its `\n` is left for next time. A log that got shorter (removed and recreated, or rotated) is read again
    /// from its start. A missing log is no lines.
    pub fn read_new(&mut self) -> Vec<Result<Event, ReadError>> {
        let Ok(mut f) = fs::File::open(&self.path) else {
            self.offset = 0;
            return Vec::new();
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
        }
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(self.offset)).is_err() || f.read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        let Some(end) = buf.iter().rposition(|b| *b == b'\n') else {
            return Vec::new();
        };
        self.offset += end as u64 + 1;
        buf[..end]
            .split(|b| *b == b'\n')
            .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
            .map(parse::<Event>)
            .filter(|r| !matches!(r, Err(ReadError::OlderSchema(_))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::model::Body;
    use crate::store::tests::scratch;
    use std::io::Write;

    #[test]
    fn reads_snapshots_and_reports_bad_ones() {
        let t = scratch("read");
        let s = Store::new(&t.0, "work").unwrap();
        s.update_task("a", true, |_| {}).unwrap();
        s.update_task("b", true, |_| {}).unwrap();
        let dir = s.dir().join("tasks");
        fs::write(dir.join("bad.json"), "{").unwrap();
        fs::write(dir.join("later.json"), r#"{"schema": 3}"#).unwrap();
        fs::write(dir.join("old.json"), r#"{"schema": 1, "leaf": "old"}"#).unwrap();
        fs::write(dir.join(".x.tmp.1.2"), "{").unwrap();
        let ctx = Context::new(&t.0, "work");
        let got: Vec<_> = ctx
            .tasks()
            .into_iter()
            .map(|(p, r)| {
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    r.map(|t| t.leaf),
                )
            })
            .collect();
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], ("a.json".into(), Ok("a".into())));
        assert_eq!(got[1], ("b.json".into(), Ok("b".into())));
        assert!(matches!(got[2].1, Err(ReadError::Bad(_))));
        assert_eq!(got[3].1, Err(ReadError::NewerSchema(3)));
        assert_eq!(got[4].1, Err(ReadError::OlderSchema(1)));
        assert_eq!(contexts(&t.0), vec!["work".to_string()]);
        assert!(matches!(
            snapshot::<Task>(&dir.join("none.json")),
            Err(ReadError::Missing)
        ));
    }

    #[test]
    fn live_sessions_skip_ended_dead_and_bad() {
        let t = scratch("live");
        let s = Store::new(&t.0, "work").unwrap();
        let o = Store::new(&t.0, "other").unwrap();
        s.update_session("a", true, |x| x.status = "working".into())
            .unwrap();
        s.update_session("b", true, |x| x.status = "ended".into())
            .unwrap();
        s.update_session("c", true, |x| {
            x.status = "idle".into();
            x.pid = Some(7)
        })
        .unwrap();
        s.update_session("d", true, |x| {
            x.status = "needs_input".into();
            x.pid = Some(8)
        })
        .unwrap();
        o.update_session("e", true, |x| x.status = "idle".into())
            .unwrap();
        fs::write(s.dir().join("sessions/bad.json"), "{").unwrap();
        fs::write(s.dir().join("sessions/old.json"), r#"{"schema": 1}"#).unwrap();
        let alive = |p: i64| p == 8;
        let ids = |v: Vec<Session>| v.into_iter().map(|s| s.session_id).collect::<Vec<_>>();
        let (live, bad) = live_sessions(&t.0, None, alive);
        assert_eq!(ids(live), ["e", "a", "d"], "by context, then file name");
        assert_eq!(
            bad.len(),
            1,
            "an older schema's file is skipped, not reported"
        );
        assert_eq!(ids(live_sessions(&t.0, Some("other"), alive).0), ["e"]);
        assert!(live_sessions(&t.0, Some("none"), alive).0.is_empty());
        assert!(
            live_sessions(&t.0.join("nowhere"), None, alive)
                .0
                .is_empty()
        );
    }

    #[test]
    fn cursor_reads_only_finished_new_lines() {
        let t = scratch("cursor");
        let s = Store::new(&t.0, "work").unwrap();
        let ev = |d: &str| {
            Event::new(
                Body::Lifecycle {
                    step: "s".into(),
                    detail: d.into(),
                },
                "t",
                "s",
                None,
                Some("l"),
            )
        };
        let path = s.log_path(Some("l"));
        let mut c = Cursor::new(&path);
        assert!(c.read_new().is_empty(), "no log yet");
        s.append(&ev("1")).unwrap();
        s.append(&ev("2")).unwrap();
        let got = c.read_new();
        assert_eq!(got.len(), 2);
        assert!(c.read_new().is_empty());

        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"schema\":1,\"kind\":\"lifecycle\"}\nnot json\n{\"schema\":2,\"kind\":\"lifecycle\"")
            .unwrap();
        let got = c.read_new();
        assert_eq!(got.len(), 1);
        assert!(matches!(got[0], Err(ReadError::Bad(_))));
        f.write_all(b",\"at\":\"t\",\"source\":\"s\",\"session_id\":null,\"leaf\":\"l\",\"step\":\"x\",\"detail\":\"\"}\n")
            .unwrap();
        let got = c.read_new();
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].as_ref().unwrap().body(),
            Some(Body::Lifecycle {
                step: "x".into(),
                detail: String::new()
            })
        );

        fs::remove_file(&path).unwrap();
        s.append(&ev("3")).unwrap();
        assert_eq!(
            c.read_new().len(),
            1,
            "a recreated log is read from its start"
        );
        assert_eq!(Context::new(&t.0, "work").logs(), vec![path]);
    }
}
