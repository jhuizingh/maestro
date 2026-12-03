//! Once-per-session markers under baton's state directory, for things said or done once a session
//! (a warning, kiro's session start). The shim keeps its own in the same place.

use std::path::PathBuf;

fn dir(kind: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("baton/hook").join(kind))
}

/// `Ok(true)` the first time `kind` is asked for in `session`, `Ok(false)` after. An error when
/// the id is not a safe file name or the marker can't be written.
pub fn first(kind: &str, session: &str) -> std::io::Result<bool> {
    let bad = || std::io::Error::other("no usable session id");
    if session.is_empty()
        || session.len() > 128
        || !session
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(bad());
    }
    let dir = dir(kind).ok_or_else(bad)?;
    std::fs::create_dir_all(&dir)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(session))
    {
        Ok(_) => {
            prune(&dir);
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Markers older than two weeks belong to sessions long gone.
fn prune(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let cutoff = std::time::Duration::from_secs(14 * 24 * 3600);
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > cutoff);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
